import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type {
  DiscoverySource,
  FetchOperation,
  ReceiptStatus,
  SourceHistoryPage,
  SourceReceipt,
} from '@/api/sources'
import { useSources, type SourcesApi } from '@/composables/useSources'
import SourceImportDialog from './SourceImportDialog.vue'
import SourcesPanel from './SourcesPanel.vue'

afterEach(() => {
  document.body.innerHTML = ''
})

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

function refreshReceipt(operationId = 'refresh_1'): SourceReceipt {
  return {
    source_id: 'approved_origin',
    operation_id: operationId,
    status: 'success',
    captured_at: '2026-12-07T01:00:05Z',
    source_kind: 'original_new_api',
    permission: 'approved_export',
    permission_reference: 'grant-1',
    acquisition: 'server_fetch',
    snapshots: [{ site_id: 's1', snapshot_id: 'n1', review_required: false }],
  }
}

function op(state: FetchOperation['state']): FetchOperation {
  const pending = state === 'reserved' || state === 'unknown'
  const failure =
    state === 'succeeded' || pending
      ? null
      : state === 'blocked_unknown'
        ? 'unknown'
        : state === 'failed'
          ? 'network'
          : state
  return {
    source_id: 'approved_origin',
    operation_id: 'refresh_1',
    state,
    failure_code: failure,
    receipt: state === 'succeeded' ? refreshReceipt() : null,
    version: 1,
    started_at: '2026-12-07T01:00:00Z',
    finished_at: pending ? null : '2026-12-07T01:00:05Z',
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

  it('刷新回执串到别的来源或操作：显示结果未知与脱敏原因，只保留查询同一操作', async () => {
    const { api, wrapper } = await setup()
    const receiptReads = api.fetchReceipts.mock.calls.length
    api.refreshSource.mockResolvedValue({ ...op('succeeded'), source_id: 'other_source' })
    await wrapper.get('button[data-action=refresh]').trigger('click')
    await flushPromises()

    expect(wrapper.find('button[data-action=refresh]').exists()).toBe(false)
    expect(wrapper.text()).toContain('等待核对')
    expect(wrapper.text()).toContain('后端返回的内容不符合约定')
    expect(api.refreshSource).toHaveBeenCalledTimes(1)
    expect(api.fetchReceipts.mock.calls.length).toBe(receiptReads)

    api.fetchFetchOperation.mockResolvedValue({ ...op('succeeded'), operation_id: 'refresh_other' })
    await wrapper.get('button[data-action=check-op]').trigger('click')
    await flushPromises()
    expect(wrapper.text()).toContain('后端返回的内容不符合约定')
    expect(api.refreshSource).toHaveBeenCalledTimes(1)
    expect(api.fetchFetchOperation).toHaveBeenCalledTimes(1)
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

  it('只有启用的 administrator_import 来源提供结构化导入入口', async () => {
    const { wrapper } = await setup([source({ acquisition: 'administrator_import' })])
    expect(wrapper.find('button[data-action=import]').exists()).toBe(true)
    wrapper.unmount()
  })

  it('server_fetch 与未启用或缺许可的来源不提供导入入口，并写明原因', async () => {
    const { wrapper } = await setup([
      source({ id: 'refresh_only', acquisition: 'server_fetch' }),
      source({ id: 'disabled', acquisition: 'administrator_import', enabled: false }),
      source({ id: 'no_permission', acquisition: 'administrator_import', permission_configured: false }),
    ])
    expect(wrapper.find('button[data-action=import]').exists()).toBe(false)
    expect(wrapper.text()).toContain('不能提交结构化导入')
    wrapper.unmount()
  })

  it('导入成功后向目录冒泡 imported', async () => {
    const api = {
      fetchDiscoverySources: vi.fn().mockResolvedValue({
        providers: [],
        sources: [source({ acquisition: 'administrator_import' })],
      }),
      fetchReceipts: vi.fn().mockResolvedValue({ latest: null, last_success: null }),
      refreshSource: vi.fn(),
      fetchFetchOperation: vi.fn(),
      fetchSiteSources: vi.fn().mockResolvedValue(historyPage),
    }
    const controller = useSources({ api: api as unknown as SourcesApi, autoLoad: false })
    await controller.loadCapabilities()
    const wrapper = mount(SourcesPanel, {
      props: { siteId: 's1', sources: controller },
      attachTo: document.body,
    })
    await flushPromises()

    await wrapper.get('button[data-action=import]').trigger('click')
    await flushPromises()
    const dialog = wrapper.findComponent(SourceImportDialog)
    expect(dialog.exists()).toBe(true)
    dialog.vm.$emit('imported')
    expect(wrapper.emitted('imported')).toHaveLength(1)

    wrapper.unmount()
  })
})
