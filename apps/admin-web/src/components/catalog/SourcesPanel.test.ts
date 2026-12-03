import { flushPromises, mount } from '@vue/test-utils'
import { describe, expect, it, vi } from 'vitest'
import type {
  DiscoverySource,
  FetchOperation,
  ReceiptStatus,
  SourceHistoryPage,
  SourceReceipt,
} from '@/api/sources'
import { useSources, type SourcesApi } from '@/composables/useSources'
import SourcesPanel from './SourcesPanel.vue'

function source(over: Partial<DiscoverySource> = {}): DiscoverySource {
  return {
    id: 'approved_origin',
    kind: 'original_new_api',
    enabled: true,
    permission_configured: true,
    acquisition: 'server_fetch',
    refresh_available: true,
    icon_available: false,
    ...over,
  }
}

function receipt(status: ReceiptStatus): SourceReceipt {
  return {
    source_id: 'approved_origin',
    operation_id: 'o1',
    status,
    captured_at: '2026-12-01T00:00:00Z',
    source_kind: 'original_new_api',
    permission: 'approved_export',
    permission_reference: 'grant-1',
    acquisition: 'server_fetch',
    snapshots: [],
  }
}

function op(state: FetchOperation['state']): FetchOperation {
  return {
    source_id: 'approved_origin',
    operation_id: 'refresh_1',
    state,
    failure_code: null,
    receipt: null,
    version: 1,
    started_at: '2026-12-07T01:00:00Z',
    finished_at: null,
  }
}

const historyPage: SourceHistoryPage = {
  items: [
    {
      source_id: 'discovery:approved_origin',
      stable_id: 'st1',
      snapshot_id: 'n1',
      url: 'https://origin.example/api/pricing',
      captured_at: '2026-12-01T00:00:00Z',
      review_required: true,
      raw_snapshot: {
        claimed_entry_url: null,
        projection: 'catalog.source.v1',
        fields: {
          pricing_url: { state: 'not_published', value: null, source_url: null, captured_at: null },
          category: { state: 'reported', value: 'codex', source_url: null, captured_at: null },
        },
      },
    },
  ],
  total: 2,
  limit: 10,
  cursor: '9-1',
  watermark: 9,
}

async function setup(sources: DiscoverySource[] = [source()]) {
  const api = {
    fetchDiscoverySources: vi.fn().mockResolvedValue({ providers: [], sources }),
    fetchReceipts: vi.fn().mockResolvedValue({ latest: receipt('rate_limited'), last_success: receipt('success') }),
    refreshSource: vi.fn(),
    fetchFetchOperation: vi.fn(),
    fetchSiteSources: vi.fn().mockResolvedValue(historyPage),
  }
  const controller = useSources({
    api: api as unknown as SourcesApi,
    newOperationId: () => 'refresh_1',
    autoLoad: false,
  })
  await controller.loadCapabilities()
  const wrapper = mount(SourcesPanel, { props: { siteId: 's1', sources: controller } })
  await flushPromises()
  return { api, wrapper }
}

describe('来源面板', () => {
  it('最新回执与上次成功回执分开显示，HTTP 成功以外的状态原样说明', async () => {
    const { wrapper } = await setup()
    const text = wrapper.text()
    expect(text).toContain('最新回执')
    expect(text).toContain('被限流')
    expect(text).toContain('上次成功')
    expect(text).toContain('导入成功')
  })

  it('服务端没有声明可刷新时不提供刷新按钮，并写明原因', async () => {
    const { wrapper } = await setup([source({ refresh_available: false })])
    expect(wrapper.find('button[data-action=refresh]').exists()).toBe(false)
    expect(wrapper.text()).toContain('没有声明')
  })

  it('刷新结果未知：只剩查询操作，不再提供第二次刷新，也不重复 POST', async () => {
    const { api, wrapper } = await setup()
    api.refreshSource.mockResolvedValue(op('unknown'))
    await wrapper.get('button[data-action=refresh]').trigger('click')
    await flushPromises()
    expect(wrapper.find('button[data-action=refresh]').exists()).toBe(false)
    expect(wrapper.text()).toContain('等待核对')
    api.fetchFetchOperation.mockResolvedValue(op('succeeded'))
    await wrapper.get('button[data-action=check-op]').trigger('click')
    await flushPromises()
    expect(api.refreshSource).toHaveBeenCalledTimes(1)
    expect(api.fetchFetchOperation).toHaveBeenCalledTimes(1)
    expect(wrapper.text()).toContain('刷新已完成')
  })

  it('来源记录：缺字段显示未公开／待核对，待核对标记可见，游标翻页带上游标', async () => {
    const { api, wrapper } = await setup()
    const text = wrapper.text()
    expect(text).toContain('未公开／待核对')
    expect(text).toContain('codex')
    expect(text).toContain('待核对')
    api.fetchSiteSources.mockResolvedValueOnce({ ...historyPage, cursor: null })
    await wrapper.get('button[data-action=more-history]').trigger('click')
    await flushPromises()
    expect(api.fetchSiteSources.mock.calls[1]![1]).toMatchObject({ cursor: '9-1' })
    expect(wrapper.find('button[data-action=more-history]').exists()).toBe(false)
  })
})
