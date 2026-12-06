import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { fetchSites } from '@/api/catalog'
import QualityChannelFilter from '@/components/quality/QualityChannelFilter.vue'

// 渠道筛选：只选择服务端返回的实际 ID；已加载投影立即可选，
// 打开/搜索时按需读取同源站点接口，支持分页；未选择为全部渠道。

function page(items: { id: string; name: string }[], total = items.length, current = 1) {
  return {
    items: items.map((item) => ({
      id: item.id,
      name: item.name,
      entry_url: '',
      collection_state: 'collected',
      authorization_state: 'authorized',
      group_count: 1,
    })),
    total,
    page: current,
    limit: 20,
  }
}

function asFetcher(fn: ReturnType<typeof vi.fn>): typeof fetchSites {
  return fn as unknown as typeof fetchSites
}

async function mountFilter(options: {
  modelValue?: string | null
  projection?: { siteId: string; siteName: string }[]
  fetcher?: ReturnType<typeof vi.fn>
} = {}) {
  const fetcher = options.fetcher ?? vi.fn().mockResolvedValue(page([{ id: 's2', name: '站点二' }]))
  const wrapper = mount(QualityChannelFilter, {
    props: {
      modelValue: options.modelValue ?? null,
      projection: options.projection ?? [{ siteId: 's1', siteName: '站点一' }],
      listSites: asFetcher(fetcher),
    },
    attachTo: document.body,
  })
  await flushPromises()
  return { wrapper, fetcher }
}

afterEach(() => {
  document.body.innerHTML = ''
})

describe('渠道筛选下拉', () => {
  it('打开时按需读取站点，并把已加载投影与网络结果去重合并', async () => {
    const { wrapper, fetcher } = await mountFilter()
    expect(wrapper.get('[data-testid="channel-filter-trigger"]').text()).toContain('全部渠道')

    await wrapper.get('[data-testid="channel-filter-trigger"]').trigger('click')
    await flushPromises()

    expect(fetcher).toHaveBeenCalledTimes(1)
    expect(fetcher.mock.calls[0]![0]).toMatchObject({ page: 1, limit: 20 })
    const panel = wrapper.get('[data-testid="channel-filter-panel"]')
    expect(panel.text()).toContain('站点一')
    expect(panel.text()).toContain('站点二')
    expect(panel.findAll('[role="option"]')).toHaveLength(3)
  })

  it('选择只发出实际渠道 ID；选“全部渠道”发出 null', async () => {
    const { wrapper } = await mountFilter()
    await wrapper.get('[data-testid="channel-filter-trigger"]').trigger('click')
    await flushPromises()

    await wrapper.get('[data-testid="channel-option-s2"]').trigger('click')
    expect(wrapper.emitted('update:modelValue')?.at(-1)).toEqual(['s2'])
    expect(wrapper.find('[data-testid="channel-filter-panel"]').exists()).toBe(false)

    await wrapper.get('[data-testid="channel-filter-trigger"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-testid="channel-option-all"]').trigger('click')
    expect(wrapper.emitted('update:modelValue')?.at(-1)).toEqual([null])
  })

  it('搜索按关键词重新读取第一页；分页加载更多', async () => {
    const fetcher = vi
      .fn()
      .mockResolvedValueOnce(page([{ id: 's2', name: '站点二' }], 40, 1))
      .mockResolvedValueOnce(page([{ id: 's2', name: '站点二' }], 40, 2))
      .mockResolvedValueOnce(page([{ id: 's9', name: '站点九' }], 1, 1))
    const { wrapper } = await mountFilter({ fetcher })
    await wrapper.get('[data-testid="channel-filter-trigger"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-testid="channel-filter-more"]').exists()).toBe(true)

    await wrapper.get('[data-testid="channel-filter-more"]').trigger('click')
    await flushPromises()
    expect(fetcher.mock.calls[1]![0]).toMatchObject({ page: 2 })

    await wrapper.get('[data-testid="channel-filter-search"]').setValue('站点九')
    await wrapper.get('[data-testid="channel-filter-search-submit"]').trigger('click')
    await flushPromises()
    expect(fetcher.mock.calls[2]![0]).toMatchObject({ q: '站点九', page: 1 })
    expect(wrapper.get('[data-testid="channel-filter-panel"]').text()).toContain('站点九')
  })

  it('读取失败时保留已加载投影，并给出可重试说明', async () => {
    const fetcher = vi.fn().mockRejectedValue(new Error('offline'))
    const { wrapper } = await mountFilter({ fetcher })
    await wrapper.get('[data-testid="channel-filter-trigger"]').trigger('click')
    await flushPromises()

    expect(wrapper.get('[data-testid="channel-filter-error"]').text()).toContain('读取失败')
    expect(wrapper.get('[data-testid="channel-filter-panel"]').text()).toContain('站点一')
    await wrapper.get('[data-testid="channel-option-s1"]').trigger('click')
    expect(wrapper.emitted('update:modelValue')?.at(-1)).toEqual(['s1'])
  })

  it('已选渠道优先显示名称；找不到时显示实际 ID，不猜身份', async () => {
    const { wrapper } = await mountFilter({ modelValue: 's2' })
    expect(wrapper.get('[data-testid="channel-filter-trigger"]').text()).toContain('渠道 s2')
    await wrapper.get('[data-testid="channel-filter-trigger"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-testid="channel-filter-trigger"]').text()).toContain('站点二')

    await wrapper.setProps({ modelValue: 'unknown-id' })
    expect(wrapper.get('[data-testid="channel-filter-trigger"]').text()).toContain('渠道 unknown-id')
  })

  it('默认只读名称；重名渠道才并排显示精确 ID，并仍按 ID 选择', async () => {
    const fetcher = vi
      .fn()
      .mockResolvedValue(page([{ id: 's7', name: '站点一' }, { id: 's8', name: '站点八' }]))
    const { wrapper } = await mountFilter({ fetcher })
    await wrapper.get('[data-testid="channel-filter-trigger"]').trigger('click')
    await flushPromises()

    // s1 与 s7 同名：显示 ID 以区分；名称唯一的渠道不显示内部 ID。
    expect(wrapper.get('[data-testid="channel-option-s1"]').text()).toContain('s1')
    expect(wrapper.get('[data-testid="channel-option-s7"]').text()).toContain('s7')
    expect(wrapper.get('[data-testid="channel-option-s8"]').text()).not.toContain('s8')
    expect(wrapper.get('[data-testid="channel-filter-panel"]').text()).not.toContain('只选择服务端')

    await wrapper.get('[data-testid="channel-option-s7"]').trigger('click')
    expect(wrapper.emitted('update:modelValue')?.at(-1)).toEqual(['s7'])
  })

  it('Esc 关闭弹出层', async () => {
    const { wrapper } = await mountFilter()
    await wrapper.get('[data-testid="channel-filter-trigger"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-testid="channel-filter-trigger"]').trigger('keydown', { key: 'Escape' })
    expect(wrapper.find('[data-testid="channel-filter-panel"]').exists()).toBe(false)
  })
})
