import { mount, type VueWrapper } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import type { RecentListing } from '@/api/operations'
import OperationsRecentPanel from './OperationsRecentPanel.vue'

// 面板回归：available 展示三种分类与当前可用、下架分开；截断/空窗口如实；
// unavailable/invalid/unsupported 不显示任何条目。

function open(recent: RecentListing): VueWrapper {
  return mount(OperationsRecentPanel, { props: { recent }, attachTo: document.body })
}

function available(over: Partial<Extract<RecentListing, { state: 'available' }>> = {}): Extract<RecentListing, { state: 'available' }> {
  return {
    state: 'available',
    category_key: 'codex',
    model_key: 'fixture-model',
    as_of: '2026-12-03T12:00:00.123456Z',
    window_start: '2026-11-03T12:00:00.123456Z',
    window_end: '2026-12-03T12:00:00.123456Z',
    scope_complete: true,
    truncated: false,
    scanned: 5,
    authorized_sources: 4,
    without_window_proof: 1,
    historic_coverage: 'unknown',
    items: [
      {
        site_id: 'site-1',
        group_id: 'group-1',
        event_id: 'event-a',
        source: 'publisher_ledger',
        classification: 'first_publication',
        occurred_at: '2026-12-02T09:00:00.000000Z',
        recorded_at: '2026-12-02T09:00:05.000000Z',
        generation: 1,
        predecessor: 'event-0',
        evidence_digest: '0'.repeat(63) + '1',
        currently_available: true,
      },
      {
        site_id: 'site-2',
        group_id: 'group-3',
        event_id: 'event-c',
        source: 'publisher_ledger',
        classification: 'relist',
        occurred_at: '2026-11-20T08:00:00.000000Z',
        recorded_at: '2026-11-20T08:00:05.000000Z',
        generation: 2,
        predecessor: 'event-0',
        evidence_digest: '0'.repeat(63) + '3',
        currently_available: false,
      },
    ],
    ...over,
  }
}

describe('最近上新面板', () => {
  it('available：三种分类区分展示，当前可用与下架分开', () => {
    const wrapper = open(available())
    const items = wrapper.findAll('[data-testid=ops-recent-items] li')
    expect(items).toHaveLength(2)
    expect(wrapper.find('[data-classification=first_publication]').exists()).toBe(true)
    expect(wrapper.find('[data-classification=relist]').exists()).toBe(true)
    expect(items[0]!.find('[data-testid=ops-recent-unavailable]').exists()).toBe(false)
    expect(items[1]!.find('[data-testid=ops-recent-unavailable]').exists()).toBe(true)
    expect(items[1]!.attributes('data-available')).toBe('false')
    // 分类文案：首次发布 vs 重新上架
    expect(wrapper.text()).toContain('首次发布')
    expect(wrapper.text()).toContain('重新上架')
    // 证据引用与覆盖计数（口径说明默认收进帮助入口）
    expect(wrapper.text()).toContain('证据')
    expect(wrapper.find('[data-testid=ops-recent-coverage]').text()).toContain('无窗口证明 1')
  })

  it('available：截断与空窗口如实展示', () => {
    const truncated = open(available({ truncated: true, scope_complete: false }))
    expect(truncated.find('[data-state=truncated]').exists()).toBe(true)
    const empty = open(available({ items: [], scanned: 2, authorized_sources: 2, without_window_proof: 2 }))
    expect(empty.find('[data-state=no-items]').exists()).toBe(true)
    expect(empty.text()).toContain('窗口内没有已验真的发布记录')
    expect(empty.text()).toContain('不代表历史上从未发布')
  })

  it('模型键只是筛选条件，不是发布证据', async () => {
    const wrapper = open(available())
    // 默认不展开口径；解释放在帮助入口里。
    expect(wrapper.text()).not.toContain('不是“这次发布了这个模型”的证据')
    const help = wrapper.get('button[aria-label="最近上新口径：说明"]')
    await help.trigger('click')
    await new Promise((resolve) => setTimeout(resolve, 0))
    const panel = document.body.querySelector('[role="dialog"]')!
    expect(panel.textContent).toContain('不是“这次发布了这个模型”的证据')
    expect(panel.textContent).toContain('不代表可调用')
  })

  it('按发布分类筛选：只留所选分类，切回“全部”恢复', async () => {
    const wrapper = open(available())
    const chip = (label: string) =>
      wrapper
        .findAll('[aria-label="按发布分类筛选最近上新"] button')
        .find((item) => item.text().startsWith(label))!

    expect(
      wrapper
        .findAll('[aria-label="按发布分类筛选最近上新"] button')
        .map((item) => item.text().replace(/\s+/g, ' ').trim()),
    ).toEqual(['全部 2', '首次发布 1', '已验真发布 0', '重新上架 1'])

    await chip('重新上架').trigger('click')
    expect(wrapper.findAll('[data-testid=ops-recent-items] li')).toHaveLength(1)
    expect(wrapper.find('[data-classification=relist]').exists()).toBe(true)
    expect(wrapper.find('[data-classification=first_publication]').exists()).toBe(false)

    await chip('首次发布').trigger('click')
    expect(wrapper.findAll('[data-testid=ops-recent-items] li')).toHaveLength(1)
    expect(wrapper.find('[data-classification=first_publication]').exists()).toBe(true)

    await chip('已验真发布').trigger('click')
    expect(wrapper.findAll('[data-testid=ops-recent-items] li')).toHaveLength(0)
    expect(wrapper.find('[data-state=filtered-empty]').exists()).toBe(true)

    await chip('全部').trigger('click')
    expect(wrapper.findAll('[data-testid=ops-recent-items] li')).toHaveLength(2)
  })

  it('unavailable/invalid/unsupported：不显示任何条目', () => {
    const unavailable = open({
      state: 'unavailable',
      reason: 'verified_first_publication_source_missing',
      provenance: 'catalog_listing_state_only',
      historic_coverage: 'unknown',
    })
    expect(unavailable.find('[data-state=unavailable]').exists()).toBe(true)
    expect(unavailable.text()).toContain('暂不可用')
    expect(unavailable.text()).toContain('verified_first_publication_source_missing')

    const invalid = open({ state: 'invalid' })
    expect(invalid.find('[data-state=invalid]').exists()).toBe(true)
    expect(invalid.text()).toContain('已整体丢弃')

    const unsupported = open({ state: 'unsupported' })
    expect(unsupported.find('[data-state=unsupported]').exists()).toBe(true)
    for (const wrapper of [unavailable, invalid, unsupported]) {
      expect(wrapper.text()).not.toContain('event-')
      expect(wrapper.text()).not.toContain('group-')
      expect(wrapper.findAll('li')).toHaveLength(0)
    }
  })
})
