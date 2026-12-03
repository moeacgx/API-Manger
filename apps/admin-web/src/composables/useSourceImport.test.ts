import { describe, expect, it, vi } from 'vitest'
import { CatalogApiError } from '@/api/catalog'
import type { SourceReceipt } from '@/api/sources'
import { useSourceImport, type SourceImportApi } from './useSourceImport'

// 导入状态机：200 不等于成功；未知结果先读回执；只有完全匹配的回执才算证据；
// 未知时只允许同一操作号与同一请求体重放；409 必须读回执后改操作号。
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

function setup() {
  const api = {
    importSource: vi.fn(),
    fetchReceipts: vi.fn(),
  }
  const importer = useSourceImport({
    api: api as unknown as SourceImportApi,
    newOperationId: () => 'import_new',
  })
  importer.selectSource('administrator_one', 'administrator')
  return { api, importer }
}

describe('结构化导入状态机', () => {
  it('只有本地检查通过且来源类型匹配才能提交', async () => {
    const { api, importer } = setup()
    expect(importer.phase.value).toBe('empty')
    importer.setText(documentText())
    expect(importer.phase.value).toBe('ready')
    expect(importer.canSubmit.value).toBe(true)

    importer.setText('{}')
    expect(importer.phase.value).toBe('invalid')
    expect(importer.canSubmit.value).toBe(false)
    await importer.submit()
    expect(api.importSource).not.toHaveBeenCalled()
  })

  it('success 回执成为本次结果，并保留不可变请求', async () => {
    const { api, importer } = setup()
    api.importSource.mockResolvedValue(receipt())
    importer.setText(documentText())
    await importer.submit()

    expect(api.importSource).toHaveBeenCalledTimes(1)
    const [sourceId, sent] = api.importSource.mock.calls[0]!
    expect(sourceId).toBe('administrator_one')
    expect(sent.operation_id).toBe('import_one')
    expect(importer.state.value.result?.kind).toBe('receipt')
    expect(importer.outcomeIsSuccess.value).toBe(true)
    expect(importer.state.value.submitted?.body).toBe(JSON.stringify(sent))
  })

  it('HTTP 200 的非 success 回执单独处理，不算成功', async () => {
    const { api, importer } = setup()
    api.importSource.mockResolvedValue(receipt({ status: 'invalid_data', snapshots: [] }))
    importer.setText(documentText())
    await importer.submit()

    expect(importer.state.value.result?.kind).toBe('receipt')
    expect(importer.outcomeIsSuccess.value).toBe(false)
  })

  it('未知结果先读回执；读取不会自动重发，之后才解锁同一请求重放', async () => {
    const { api, importer } = setup()
    api.importSource.mockRejectedValueOnce(new CatalogApiError('network'))
    importer.setText(documentText())
    await importer.submit()

    expect(importer.phase.value).toBe('unknown')
    expect(importer.canReplay.value).toBe(false)

    api.fetchReceipts.mockResolvedValue({
      latest: receipt({ operation_id: 'someone_else' }),
      last_success: null,
    })
    await importer.readReceipts()
    expect(api.importSource).toHaveBeenCalledTimes(1)
    expect(importer.state.value.receiptsRead).toBe(true)
    // 不匹配的 latest 不能证明没有写入，结果仍是未知。
    expect(importer.phase.value).toBe('unknown')
    expect(importer.canReplay.value).toBe(true)

    api.importSource.mockResolvedValueOnce(receipt())
    await importer.replaySameRequest()
    expect(api.importSource).toHaveBeenCalledTimes(2)
    expect(JSON.stringify(api.importSource.mock.calls[1]![1])).toBe(
      JSON.stringify(api.importSource.mock.calls[0]![1]),
    )
    expect(importer.state.value.result?.kind).toBe('receipt')
  })

  it('未知结果后编辑草稿不会改变重放内容，也不能换操作号提交', async () => {
    const { api, importer } = setup()
    api.importSource.mockRejectedValueOnce(new CatalogApiError('timeout'))
    importer.setText(documentText())
    await importer.submit()

    importer.setText(documentText('import_two'))
    expect(importer.phase.value).toBe('unknown')
    expect(importer.canSubmit.value).toBe(false)

    api.fetchReceipts.mockResolvedValue({ latest: null, last_success: null })
    await importer.readReceipts()
    api.importSource.mockResolvedValueOnce(receipt())
    await importer.replaySameRequest()
    expect(api.importSource.mock.calls[1]![1].operation_id).toBe('import_one')
  })

  it('历史回执即使来源与操作号相同，也不能结算未知请求', async () => {
    const { api, importer } = setup()
    api.importSource.mockRejectedValueOnce(new CatalogApiError('invalid_response', 200))
    importer.setText(documentText())
    await importer.submit()

    api.fetchReceipts.mockResolvedValue({
      latest: receipt({ status: 'success' }),
      last_success: receipt({ status: 'success' }),
    })
    await importer.readReceipts()
    // GET 没有请求指纹；同操作号的历史成功不能证明本次请求体已写入。
    expect(importer.state.value.result?.kind).toBe('unknown')
    expect(importer.outcomeIsSuccess.value).toBe(false)
    expect(importer.canReplay.value).toBe(true)

    // 只有显式重放后、经过校验的 POST 回执才能结算。
    api.importSource.mockResolvedValueOnce(receipt())
    await importer.replaySameRequest()
    expect(importer.state.value.result?.kind).toBe('receipt')
    expect(importer.outcomeIsSuccess.value).toBe(true)
  })

  it('重放后的 409 仍需先读回执，之后修改 operation_id 才恢复提交', async () => {
    const { api, importer } = setup()
    api.importSource.mockRejectedValueOnce(new CatalogApiError('network'))
    importer.setText(documentText())
    await importer.submit()
    api.fetchReceipts.mockResolvedValue({
      latest: receipt({ status: 'success' }),
      last_success: receipt({ status: 'success' }),
    })
    await importer.readReceipts()

    api.importSource.mockRejectedValueOnce(new CatalogApiError('conflict', 409))
    await importer.replaySameRequest()
    expect(importer.phase.value).toBe('conflict')

    importer.setText(documentText('import_two'))
    expect(importer.phase.value).toBe('conflict')
    expect(importer.canSubmit.value).toBe(false)

    await importer.readReceipts()
    expect(importer.phase.value).toBe('ready')
    expect(importer.canSubmit.value).toBe(true)

    api.importSource.mockResolvedValueOnce(receipt({ operation_id: 'import_two' }))
    await importer.submit()
    expect(api.importSource.mock.calls[2]![1].operation_id).toBe('import_two')
  })

  it('首次 409 也要求显式读回执，保留草稿', async () => {
    const { api, importer } = setup()
    api.importSource.mockRejectedValueOnce(new CatalogApiError('conflict', 409))
    importer.setText(documentText())
    await importer.submit()

    expect(importer.phase.value).toBe('conflict')
    expect(importer.state.value.text).toBe(documentText())

    importer.setText(documentText('import_two'))
    expect(importer.canSubmit.value).toBe(false)
    api.fetchReceipts.mockResolvedValue({ latest: null, last_success: null })
    await importer.readReceipts()
    expect(importer.canSubmit.value).toBe(true)
  })

  it('确定性 4xx 是拒绝而非未知；修正后可以重新提交', async () => {
    const { api, importer } = setup()
    api.importSource.mockRejectedValueOnce(new CatalogApiError('invalid', 422))
    importer.setText(documentText())
    await importer.submit()

    expect(importer.state.value.result?.kind).toBe('rejected')
    expect(importer.state.value.text).toBe(documentText())
    expect(importer.phase.value).toBe('ready')

    api.importSource.mockResolvedValueOnce(receipt())
    await importer.submit()
    expect(api.importSource).toHaveBeenCalledTimes(2)
  })

  it('取消不写入结果，也不保持 busy', async () => {
    const { api, importer } = setup()
    api.importSource.mockRejectedValueOnce(new CatalogApiError('cancelled'))
    importer.setText(documentText())
    await importer.submit()
    expect(importer.state.value.busy).toBe(false)
    expect(importer.state.value.result).toBeNull()
  })

  it('读回执失败只记录错误，不改判结果', async () => {
    const { api, importer } = setup()
    api.importSource.mockRejectedValueOnce(new CatalogApiError('network'))
    importer.setText(documentText())
    await importer.submit()
    api.fetchReceipts.mockRejectedValueOnce(new CatalogApiError('network'))
    await importer.readReceipts()

    expect(importer.state.value.receiptsError).toBeInstanceOf(CatalogApiError)
    expect(importer.state.value.receiptsRead).toBe(false)
    expect(importer.phase.value).toBe('unknown')
  })

  it('换来源会丢弃旧来源的迟来响应', async () => {
    const { api, importer } = setup()
    let resolveImport!: (value: SourceReceipt) => void
    api.importSource.mockReturnValueOnce(
      new Promise<SourceReceipt>((resolve) => {
        resolveImport = resolve
      }),
    )
    importer.setText(documentText())
    const pending = importer.submit()

    importer.selectSource('other_source', 'administrator')
    resolveImport(receipt())
    await pending

    expect(importer.state.value.sourceId).toBe('other_source')
    expect(importer.state.value.result).toBeNull()
    expect(importer.state.value.submitted).toBeNull()
  })

  it('重复选择同一来源不会清空正在编辑的草稿', () => {
    const { importer } = setup()
    importer.setText(documentText())
    importer.selectSource('administrator_one', 'administrator')
    expect(importer.state.value.text).toBe(documentText())
    expect(importer.phase.value).toBe('ready')
  })

  it('未读回执时不能重放', async () => {
    const { api, importer } = setup()
    api.importSource.mockRejectedValueOnce(new CatalogApiError('network'))
    importer.setText(documentText())
    await importer.submit()

    const result = await importer.replaySameRequest()
    expect(result.ok).toBe(false)
    expect(api.importSource).toHaveBeenCalledTimes(1)
  })

  it('POST 成功响应必须与来源、操作号和来源类型一致，否则按未知处理', async () => {
    const { api, importer } = setup()
    api.importSource.mockResolvedValue(receipt({ source_id: 'other_source' }))
    importer.setText(documentText())
    await importer.submit()

    expect(importer.state.value.result?.kind).toBe('unknown')
    expect(importer.outcomeIsSuccess.value).toBe(false)
    expect(importer.state.value.busy).toBe(false)
  })

  it('结构不合法的 POST 成功响应按未知处理', async () => {
    for (const response of [
      null,
      {},
      receipt({ snapshots: [] }),
      receipt({ captured_at: 'not-a-date' }),
      receipt({ snapshots: [{ site_id: '', snapshot_id: 'n', review_required: false }] }),
    ]) {
      const { api, importer } = setup()
      api.importSource.mockResolvedValue(response as unknown as SourceReceipt)
      importer.setText(documentText())
      await importer.submit()

      expect(importer.state.value.result?.kind).toBe('unknown')
      expect(importer.outcomeIsSuccess.value).toBe(false)
    }
  })

  it('409 即使有匹配的历史成功回执也保持冲突，改操作号后才恢复', async () => {
    const { api, importer } = setup()
    api.importSource.mockRejectedValueOnce(new CatalogApiError('conflict', 409))
    importer.setText(documentText())
    await importer.submit()
    api.fetchReceipts.mockResolvedValue({
      latest: receipt({ status: 'success' }),
      last_success: receipt({ status: 'success' }),
    })
    await importer.readReceipts()

    expect(importer.state.value.result?.kind).toBe('conflict')
    expect(importer.conflictResolved.value).toBe(false)
    expect(importer.canSubmit.value).toBe(false)

    importer.setText(documentText('import_two'))
    expect(importer.conflictResolved.value).toBe(true)
    expect(importer.canSubmit.value).toBe(true)
  })

  it('提交进行中不能同时读取回执，忙标记不会卡住', async () => {
    const { api, importer } = setup()
    let resolveImport!: (value: SourceReceipt) => void
    api.importSource.mockReturnValueOnce(
      new Promise<SourceReceipt>((resolve) => {
        resolveImport = resolve
      }),
    )
    importer.setText(documentText())
    const pending = importer.submit()
    expect(importer.state.value.busy).toBe(true)

    const read = await importer.readReceipts()
    expect(read.ok).toBe(false)
    expect(api.fetchReceipts).not.toHaveBeenCalled()

    resolveImport(receipt())
    await pending
    expect(importer.state.value.busy).toBe(false)
    expect(importer.state.value.result?.kind).toBe('receipt')
  })

  it('读取回执进行中不能提交，读取结束后标志复位', async () => {
    const { api, importer } = setup()
    api.importSource.mockRejectedValueOnce(new CatalogApiError('network'))
    importer.setText(documentText())
    await importer.submit()

    let resolveRead!: (value: unknown) => void
    api.fetchReceipts.mockReturnValueOnce(
      new Promise((resolve) => {
        resolveRead = resolve
      }),
    )
    const pendingRead = importer.readReceipts()
    expect(importer.state.value.reading).toBe(true)
    expect(importer.canSubmit.value).toBe(false)

    const rejected = await importer.submit()
    expect(rejected.ok).toBe(false)
    expect(api.importSource).toHaveBeenCalledTimes(1)

    resolveRead({ latest: null, last_success: null })
    await pendingRead
    expect(importer.state.value.reading).toBe(false)
    expect(importer.state.value.receiptsRead).toBe(true)
  })

  it('换来源时迟到的回执读取不会写入新来源', async () => {
    const { api, importer } = setup()
    let resolveRead!: (value: unknown) => void
    api.fetchReceipts.mockReturnValueOnce(
      new Promise((resolve) => {
        resolveRead = resolve
      }),
    )
    const pending = importer.readReceipts()
    importer.selectSource('other_source', 'administrator')
    resolveRead({ latest: receipt({ source_id: 'other_source' }), last_success: null })
    await pending

    expect(importer.state.value.sourceId).toBe('other_source')
    expect(importer.state.value.receipts).toBeNull()
    expect(importer.state.value.receiptsRead).toBe(false)
  })

  it('生成的建议操作号符合格式，但不会自动写入草稿', () => {
    const { importer } = setup()
    expect(importer.suggestOperationId()).toBe('import_new')
    expect(importer.state.value.text).toBe('')
  })
})
