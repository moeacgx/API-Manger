import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { CatalogApiError } from '@/api/catalog'
import type { DiscoverySource, SourceReceipt } from '@/api/sources'
import { useSourceImport, type SourceImportApi } from '@/composables/useSourceImport'
import SourceImportDialog from './SourceImportDialog.vue'

// 对话框只对启用的 administrator_import 来源开放；200 非成功、未知、409 都要
// 明确区别于成功，且不自动重发。
function sourceFixture(overrides: Partial<DiscoverySource> = {}): DiscoverySource {
  return {
    id: 'administrator_one',
    kind: 'administrator',
    enabled: true,
    permission_configured: true,
    acquisition: 'administrator_import',
    refresh_available: false,
    icon_available: false,
    ...overrides,
  }
}

function documentText(operationId = 'import_one'): string {
  return JSON.stringify({
    operation_id: operationId,
    captured_at: '2026-12-01T00:00:00Z',
    status: 'success',
    items: [
      {
        stable_id: 'one',
        detail_url: 'https://fiction.example.test/pricing',
        record: {
          kind: 'administrator',
          name: '虚构站点',
          website_url: 'https://fiction.example.test',
        },
      },
    ],
  })
}

function receipt(overrides: Partial<SourceReceipt> = {}): SourceReceipt {
  return {
    source_id: 'administrator_one',
    operation_id: 'import_one',
    status: 'success',
    captured_at: '2026-12-01T00:00:00Z',
    source_kind: 'administrator',
    permission: 'approved_export',
    permission_reference: 'grant-1',
    acquisition: 'administrator_import',
    snapshots: [{ site_id: 's1', snapshot_id: 'n1', review_required: false }],
    ...overrides,
  }
}

function mountDialog(sourceOverrides: Partial<DiscoverySource> = {}) {
  const api = {
    importSource: vi.fn(),
    fetchReceipts: vi.fn().mockResolvedValue({ latest: null, last_success: null }),
  }
  const importer = useSourceImport({
    api: api as unknown as SourceImportApi,
    newOperationId: () => 'import_new',
  })
  const refreshReceipts = vi.fn().mockResolvedValue(undefined)
  const wrapper = mount(SourceImportDialog, {
    props: {
      open: true,
      source: sourceFixture(sourceOverrides),
      importer,
      refreshReceipts,
    },
    attachTo: document.body,
  })
  return { api, importer, wrapper, refreshReceipts }
}

function action(name: string): HTMLButtonElement | null {
  return document.querySelector(`[data-action="${name}"]`) as HTMLButtonElement | null
}

function bodyText(): string {
  return document.body.textContent ?? ''
}

async function type(text: string) {
  const area = document.querySelector('[data-action="import-text"]') as HTMLTextAreaElement
  area.value = text
  area.dispatchEvent(new Event('input'))
  await flushPromises()
}

afterEach(() => {
  document.body.innerHTML = ''
})

describe('结构化导入对话框', () => {
  it('打开时还没有内容，提交按钮不可用', async () => {
    const { wrapper } = mountDialog()
    await flushPromises()
    expect(bodyText()).toContain('结构化 JSON 导入')
    expect(bodyText()).toContain('administrator_one')
    expect(action('submit-import')?.disabled).toBe(true)
    wrapper.unmount()
  })

  it('未启用、缺少许可或 server_fetch 来源都不能提交', async () => {
    for (const overrides of [
      { enabled: false },
      { permission_configured: false },
      { acquisition: 'server_fetch' as const },
    ]) {
      const { wrapper } = mountDialog(overrides)
      await flushPromises()
      expect(bodyText()).toContain('这个来源不能提交结构化导入')
      expect(action('submit-import')?.disabled).toBe(true)
      wrapper.unmount()
      document.body.innerHTML = ''
    }
  })

  it('非法 JSON 直接显示问题并禁用提交', async () => {
    const { wrapper } = mountDialog()
    await flushPromises()
    await type('{')
    expect(bodyText()).toContain('不是有效的 JSON')
    expect(action('submit-import')?.disabled).toBe(true)
    wrapper.unmount()
  })

  it('合法请求展示摘要；提交成功只刷新回执，不宣称授权或收录', async () => {
    const { api, wrapper, refreshReceipts } = mountDialog()
    api.importSource.mockResolvedValue(receipt())
    await flushPromises()
    await type(documentText())

    expect(bodyText()).toContain('虚构站点')
    expect(action('submit-import')?.disabled).toBe(false)

    action('submit-import')!.click()
    await flushPromises()

    expect(api.importSource).toHaveBeenCalledTimes(1)
    expect(bodyText()).toContain('本次导入成功')
    expect(bodyText()).toContain('不会授权、收录、试测或同步下游')
    expect(refreshReceipts).toHaveBeenCalledWith('administrator_one')
    expect(wrapper.emitted('imported')).toHaveLength(1)
    wrapper.unmount()
  })

  it('HTTP 200 的非 success 回执单独说明，且不通知目录刷新为成功', async () => {
    const { api, wrapper } = mountDialog()
    api.importSource.mockResolvedValue(receipt({ status: 'invalid_data', snapshots: [] }))
    await flushPromises()
    await type(documentText())
    action('submit-import')!.click()
    await flushPromises()

    expect(bodyText()).toContain('HTTP 200，但这次没有成功写入')
    expect(bodyText()).toContain('数据不合格')
    expect(wrapper.emitted('imported')).toBeUndefined()
    wrapper.unmount()
  })

  it('未知结果先读回执，之后才允许同操作号同请求体重放', async () => {
    const { api, wrapper } = mountDialog()
    api.importSource.mockRejectedValueOnce(new CatalogApiError('network'))
    await flushPromises()
    await type(documentText())
    action('submit-import')!.click()
    await flushPromises()

    expect(bodyText()).toContain('结果未知，先读取回执')
    expect(action('replay-import')?.disabled).toBe(true)

    action('read-import-receipts')!.click()
    await flushPromises()
    expect(action('replay-import')?.disabled).toBe(false)

    api.importSource.mockResolvedValueOnce(receipt())
    action('replay-import')!.click()
    await flushPromises()

    expect(api.importSource).toHaveBeenCalledTimes(2)
    expect(JSON.stringify(api.importSource.mock.calls[1]![1])).toBe(
      JSON.stringify(api.importSource.mock.calls[0]![1]),
    )
    expect(bodyText()).toContain('本次导入成功')
    wrapper.unmount()
  })

  it('409 冲突保留草稿；读回执并修改 operation_id 后才能再次提交', async () => {
    const { api, wrapper } = mountDialog()
    api.importSource.mockRejectedValueOnce(new CatalogApiError('conflict', 409))
    await flushPromises()
    await type(documentText())
    action('submit-import')!.click()
    await flushPromises()

    expect(bodyText()).toContain('操作号冲突（409）')
    expect(action('submit-import')?.disabled).toBe(true)

    action('read-import-receipts')!.click()
    await flushPromises()
    await type(documentText('import_two'))
    expect(action('submit-import')?.disabled).toBe(false)

    api.importSource.mockResolvedValueOnce(receipt({ operation_id: 'import_two' }))
    action('submit-import')!.click()
    await flushPromises()
    expect(api.importSource.mock.calls[1]![1].operation_id).toBe('import_two')
    wrapper.unmount()
  })

  it('填入示例会生成可通过检查的草稿', async () => {
    const { wrapper } = mountDialog()
    await flushPromises()
    action('import-template')!.click()
    await flushPromises()
    const area = document.querySelector('[data-action="import-text"]') as HTMLTextAreaElement
    expect(area.value).toContain('import_one')
    expect(action('submit-import')?.disabled).toBe(false)
    wrapper.unmount()
  })

  it('POST 回执与本次来源不一致时按未知处理，不通知成功', async () => {
    const { api, wrapper } = mountDialog()
    api.importSource.mockResolvedValue(receipt({ source_id: 'other_source' }))
    await flushPromises()
    await type(documentText())
    action('submit-import')!.click()
    await flushPromises()

    expect(bodyText()).toContain('结果未知')
    expect(bodyText()).not.toContain('本次导入成功')
    expect(wrapper.emitted('imported')).toBeUndefined()
    expect(action('replay-import')?.disabled).toBe(true)
    wrapper.unmount()
  })

  it('结构不合法的 POST 成功响应按未知处理，不通知成功', async () => {
    const { api, wrapper } = mountDialog()
    api.importSource.mockResolvedValue(null)
    await flushPromises()
    await type(documentText())
    action('submit-import')!.click()
    await flushPromises()

    expect(bodyText()).toContain('结果未知')
    expect(bodyText()).not.toContain('本次导入成功')
    expect(wrapper.emitted('imported')).toBeUndefined()
    wrapper.unmount()
  })

  it('未知后读取到同操作号历史成功，也不显示成功，只解锁重放', async () => {
    const { api, wrapper } = mountDialog()
    api.importSource.mockRejectedValueOnce(new CatalogApiError('network'))
    await flushPromises()
    await type(documentText())
    action('submit-import')!.click()
    await flushPromises()

    api.fetchReceipts.mockResolvedValueOnce({ latest: receipt(), last_success: receipt() })
    action('read-import-receipts')!.click()
    await flushPromises()

    expect(bodyText()).toContain('结果未知')
    expect(bodyText()).not.toContain('本次导入成功')
    expect(wrapper.emitted('imported')).toBeUndefined()
    expect(action('replay-import')?.disabled).toBe(false)
    wrapper.unmount()
  })

  it('409 读取到匹配历史成功也不改判，必须改操作号', async () => {
    const { api, wrapper } = mountDialog()
    api.importSource.mockRejectedValueOnce(new CatalogApiError('conflict', 409))
    await flushPromises()
    await type(documentText())
    action('submit-import')!.click()
    await flushPromises()

    api.fetchReceipts.mockResolvedValueOnce({ latest: receipt(), last_success: receipt() })
    action('read-import-receipts')!.click()
    await flushPromises()

    expect(bodyText()).toContain('操作号冲突（409）')
    expect(action('submit-import')?.disabled).toBe(true)

    await type(documentText('import_two'))
    expect(action('submit-import')?.disabled).toBe(false)
    wrapper.unmount()
  })

  it('读取回执进行中禁用提交', async () => {
    const { api, wrapper } = mountDialog()
    api.importSource.mockResolvedValue(receipt())
    await flushPromises()
    await type(documentText())
    action('submit-import')!.click()
    await flushPromises()

    let resolveRead!: (value: unknown) => void
    api.fetchReceipts.mockReturnValueOnce(
      new Promise((resolve) => {
        resolveRead = resolve
      }),
    )
    action('read-panel-receipts')!.click()
    await flushPromises()
    expect(action('submit-import')?.disabled).toBe(true)

    resolveRead({ latest: null, last_success: null })
    await flushPromises()
    expect(action('submit-import')?.disabled).toBe(false)
    wrapper.unmount()
  })

  it('超过 1 MiB 的文件不读取并说明原因', async () => {
    const { wrapper } = mountDialog()
    await flushPromises()
    const input = document.querySelector('input[type="file"]') as HTMLInputElement
    const file = new File(['x'], 'big.json', { type: 'application/json' })
    Object.defineProperty(file, 'size', { value: 1_048_577 })
    Object.defineProperty(input, 'files', { value: [file], configurable: true })
    input.dispatchEvent(new Event('change'))
    await flushPromises()

    expect(bodyText()).toContain('超过 1 MiB')
    const area = document.querySelector('[data-action="import-text"]') as HTMLTextAreaElement
    expect(area.value).toBe('')
    wrapper.unmount()
  })
})
