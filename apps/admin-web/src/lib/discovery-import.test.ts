import { describe, expect, it } from 'vitest'
import {
  MAX_IMPORT_BYTES,
  MAX_RECEIPT_SNAPSHOTS,
  formatImportBytes,
  importTemplate,
  inspectImportText,
  isRfc3339DateTime,
  isUsableImportOperationId,
  newImportOperationId,
  receiptMatchesOperation,
  sourceUrlIssue,
  validateReceiptsEnvelope,
  validateSourceReceipt,
} from './discovery-import'

// 本地检查只提前拦下服务端会拒绝的请求；服务端仍是权威。
// 这里覆盖编码、大小、操作号、时间、类型、字段形状和来源类型。
function administratorDoc(overrides: Record<string, unknown> = {}) {
  return {
    operation_id: 'import_one',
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
          pricing_url: 'https://fiction.example.test/pricing',
          facts: {
            category: '虚构分类',
            declared_models: [
              { name: 'm', price: '0.25', currency: 'CNY', billing_unit: 'request' },
            ],
            groups: [{ key: 'g', name: '分组', multiplier: '2' }],
          },
        },
      },
    ],
    ...overrides,
  }
}

const text = (value: unknown) => JSON.stringify(value)
const paths = (value: ReturnType<typeof inspectImportText>) => value.errors.map((item) => item.path)

describe('结构化导入的本地检查', () => {
  it('保留管理员分组描述，拒绝超过服务端字节上限的说明', () => {
    const input = (description: string) => {
      const doc = administratorDoc()
      Object.assign(doc.items[0]!.record.facts.groups[0]!, { description })
      return inspectImportText(text(doc), 'administrator')
    }
    const value = input('仅限对话')
    expect(value.ok).toBe(true)
    expect(value.request?.items?.[0]?.record).toMatchObject({ facts: { groups: [{ description: '仅限对话' }] } })
    expect(paths(input('组'.repeat(1366)))).toContain('items[0].record.facts.groups[0].description')
  })

  it('接受管理员资料并把缺省字段整理成可提交请求', () => {
    const result = inspectImportText(text(administratorDoc()), 'administrator')
    expect(result.ok).toBe(true)
    expect(result.errors).toEqual([])
    expect(result.request?.operation_id).toBe('import_one')
    expect(result.summary).toMatchObject({
      itemCount: 1,
      modelCount: 1,
      groupCount: 1,
    })
    expect(result.summary?.items[0]).toMatchObject({
      stableId: 'one',
      kind: 'administrator',
      name: '虚构站点',
      websiteUrl: 'https://fiction.example.test',
    })
    expect(result.bytes).toBeLessThanOrEqual(MAX_IMPORT_BYTES)
  })

  it('接受 Veridrop 的 label / homepage / endpoint / detected_models', () => {
    const result = inspectImportText(
      text({
        operation_id: 'v1',
        captured_at: '2026-12-01T00:00:00Z',
        status: 'success',
        items: [
          {
            stable_id: 'v',
            detail_url: 'https://fiction.example.test/relays',
            record: {
              kind: 'veridrop',
              label: '检测来源',
              homepage: 'https://fiction.example.test',
              endpoint: 'https://fiction.example.test/relays',
              detected_models: ['m1'],
            },
          },
        ],
      }),
      'veridrop',
    )
    expect(result.ok).toBe(true)
    expect(result.summary?.items[0]?.name).toBe('检测来源')
  })

  it('接受原始 NewAPI 定价，并丢弃扩展字段', () => {
    const result = inspectImportText(
      text({
        operation_id: 'n1',
        captured_at: '2026-12-01T00:00:00Z',
        status: 'success',
        items: [
          {
            stable_id: 'n',
            detail_url: 'https://fiction.example.test/api/pricing',
            record: {
              kind: 'original_new_api',
              name: '原站',
              website_url: 'https://fiction.example.test',
              pricing: {
                success: true,
                vendor: 'ignored',
                data: [
                  {
                    model_name: 'm',
                    quota_type: 1,
                    model_price: 0.25,
                    extended: true,
                  },
                ],
                group_ratio: { default: 2 },
                group_names: { default: '默认' },
                usable_group: { default: ' 按量计费 ', invalid: { text: '无效' }, blank: '  ' },
              },
            },
          },
        ],
      }),
      'original_new_api',
    )
    expect(result.ok).toBe(true)
    const record = result.request?.items?.[0]?.record
    expect(record).toMatchObject({ kind: 'original_new_api', name: '原站', pricing: { usable_group: { default: '按量计费' } } })
    expect(JSON.stringify(record)).not.toContain('ignored')
    expect(result.summary).toMatchObject({ modelCount: 1, groupCount: 1 })
  })

  it('pricing.success=false 仍可提交，但提示会得到 invalid_data 回执', () => {
    const result = inspectImportText(
      text({
        operation_id: 'n2',
        captured_at: '2026-12-01T00:00:00Z',
        status: 'success',
        items: [
          {
            stable_id: 'n',
            detail_url: 'https://fiction.example.test/api/pricing',
            record: {
              kind: 'original_new_api',
              name: '原站',
              pricing: { success: false },
            },
          },
        ],
      }),
      'original_new_api',
    )
    expect(result.ok).toBe(true)
    expect(result.warnings.some((item) => item.message.includes('invalid_data'))).toBe(true)
  })

  it('忽略 UTF-8 BOM 并给出提示', () => {
    const result = inspectImportText(`﻿${text(administratorDoc())}`, 'administrator')
    expect(result.ok).toBe(true)
    expect(result.warnings.some((item) => item.path === '文件')).toBe(true)
  })

  it('空内容、超过 1 MiB、非法 UTF-8 和孤立代理字符都拒绝', () => {
    expect(inspectImportText('   ', 'administrator').errors[0]?.path).toBe('文件')
    const huge = 'a'.repeat(MAX_IMPORT_BYTES + 1)
    expect(paths(inspectImportText(huge, 'administrator'))).toContain('文件')
    expect(
      inspectImportText(text({ note: '�' }), 'administrator').errors.some((item) =>
        item.message.includes('UTF-8'),
      ),
    ).toBe(true)
    expect(
      inspectImportText('{"note":"\uD800"}', 'administrator').errors.some((item) =>
        item.message.includes('代理'),
      ),
    ).toBe(true)
  })

  it('拒绝非法 JSON、数组顶层和未知顶层字段', () => {
    expect(paths(inspectImportText('{', 'administrator'))).toContain('JSON')
    expect(paths(inspectImportText('[]', 'administrator'))).toContain('JSON')
    const result = inspectImportText(
      text({ ...administratorDoc(), extra: true }),
      'administrator',
    )
    expect(paths(result)).toContain('extra')
  })

  it.each(['', 'Import', '1import', 'has space', 'a'.repeat(65), 'import-1'])(
    '拒绝非法操作号 %j',
    (operationId) => {
      expect(isUsableImportOperationId(operationId)).toBe(false)
      const result = inspectImportText(
        text(administratorDoc({ operation_id: operationId })),
        'administrator',
      )
      expect(paths(result)).toContain('operation_id')
    },
  )

  it('操作号最多 64 字符，并在失败后提示不能靠换号绕过', () => {
    const ok = inspectImportText(
      text(administratorDoc({ operation_id: `i${'a'.repeat(63)}` })),
      'administrator',
    )
    expect(isUsableImportOperationId(`i${'a'.repeat(63)}`)).toBe(true)
    expect(ok.ok).toBe(true)
    const bad = inspectImportText(text(administratorDoc({ operation_id: 'Bad' })), 'administrator')
    expect(bad.errors.find((item) => item.path === 'operation_id')?.message).toContain('绕过')
  })

  it('captured_at 必须是带时区的真实 RFC 3339 时间', () => {
    expect(isRfc3339DateTime('2026-12-01T00:00:00Z')).toBe(true)
    expect(isRfc3339DateTime('2026-12-01T00:00:00.123+08:00')).toBe(true)
    expect(isRfc3339DateTime('2026-02-29T00:00:00Z')).toBe(false)
    expect(isRfc3339DateTime('2026-02-31T00:00:00Z')).toBe(false)
    expect(isRfc3339DateTime('2026-12-01T00:00:00')).toBe(false)
    expect(isRfc3339DateTime('2026-12-01')).toBe(false)
    const result = inspectImportText(
      text(administratorDoc({ captured_at: '2026-12-01T00:00:00' })),
      'administrator',
    )
    expect(paths(result)).toContain('captured_at')
  })

  it('拒绝未知状态；非 success 带 items 直接阻断；success 无站点只给提示', () => {
    const badStatus = inspectImportText(
      text(administratorDoc({ status: 'done' })),
      'administrator',
    )
    expect(paths(badStatus)).toContain('status')

    const nonSuccess = inspectImportText(
      text(administratorDoc({ status: 'forbidden' })),
      'administrator',
    )
    expect(nonSuccess.errors.some((item) => item.path === 'items')).toBe(true)

    const empty = inspectImportText(
      text({ operation_id: 'empty', captured_at: '2026-12-01T00:00:00Z', status: 'success' }),
      'administrator',
    )
    expect(empty.ok).toBe(true)
    expect(empty.warnings.some((item) => item.path === 'items')).toBe(true)
  })

  it('拒绝超过 100 个站点', () => {
    const items = Array.from({ length: 101 }, (_, index) => ({
      stable_id: `s${index}`,
      detail_url: 'https://fiction.example.test/item',
      record: { kind: 'administrator', name: `站点 ${index}` },
    }))
    const result = inspectImportText(
      text({
        operation_id: 'many',
        captured_at: '2026-12-01T00:00:00Z',
        status: 'success',
        items,
      }),
      'administrator',
    )
    expect(paths(result)).toContain('items')
  })

  it('拒绝同批重复稳定 ID，并按字节限制长度', () => {
    const doc = administratorDoc()
    const item = (doc.items as unknown[])[0]
    const result = inspectImportText(
      text({ ...doc, items: [item, item] }),
      'administrator',
    )
    expect(result.errors.some((entry) => entry.message.includes('重复'))).toBe(true)

    const longId = '汉'.repeat(167) // 501 UTF-8 字节
    const over = inspectImportText(
      text({
        ...administratorDoc(),
        items: [
          {
            stable_id: longId,
            detail_url: 'https://fiction.example.test/a',
            record: { kind: 'administrator', name: '站点' },
          },
        ],
      }),
      'administrator',
    )
    expect(paths(over)).toContain('items[0].stable_id')
  })

  it('拒绝空稳定 ID、非 http(s) URL、带凭据或空白的地址、超长地址', () => {
    const doc = administratorDoc()
    const item = (doc.items as unknown[])[0] as Record<string, unknown>
    for (const [detail, expected] of [
      ['', 'items[0].detail_url'],
      ['javascript:alert(1)', 'items[0].detail_url'],
      ['https://user:pass@fiction.example.test/a', 'items[0].detail_url'],
      ['https://fiction example.test/a', 'items[0].detail_url'],
    ] as const) {
      const result = inspectImportText(
        text({ ...doc, items: [{ ...item, detail_url: detail }] }),
        'administrator',
      )
      expect(paths(result)).toContain(expected)
    }
    expect(sourceUrlIssue('https://fiction.example.test')).toBeNull()
    expect(sourceUrlIssue(`https://fiction.example.test/${'a'.repeat(2050)}`)).toContain('2048')
    expect(
      inspectImportText(
        text({ ...doc, items: [{ ...item, stable_id: ' ' }] }),
        'administrator',
      ).errors.some((entry) => entry.path === 'items[0].stable_id'),
    ).toBe(true)
  })

  it('拒绝记录类型与所选来源不一致', () => {
    const result = inspectImportText(text(administratorDoc()), 'price_ai')
    expect(result.errors.some((item) => item.message.includes('不一致'))).toBe(true)
  })

  it('拒绝未知字段：item / record / facts / model / group / recharge', () => {
    const doc = administratorDoc()
    const item = (doc.items as unknown[])[0] as Record<string, unknown>
    const record = item.record as Record<string, unknown>
    const facts = record.facts as Record<string, unknown>
    const cases: { path: string; doc: unknown }[] = [
      { path: 'items[0].extra', doc: { ...doc, items: [{ ...item, extra: 1 }] } },
      {
        path: 'items[0].record.extra',
        doc: { ...doc, items: [{ ...item, record: { ...record, extra: 1 } }] },
      },
      {
        path: 'items[0].record.facts.extra',
        doc: { ...doc, items: [{ ...item, record: { ...record, facts: { ...facts, extra: 1 } } }] },
      },
      {
        path: 'items[0].record.facts.declared_models[0].extra',
        doc: {
          ...doc,
          items: [
            {
              ...item,
              record: {
                ...record,
                facts: { declared_models: [{ name: 'm', extra: 1 }] },
              },
            },
          ],
        },
      },
      {
        path: 'items[0].record.facts.groups[0].extra',
        doc: {
          ...doc,
          items: [
            { ...item, record: { ...record, facts: { groups: [{ key: 'g', extra: 1 }] } } },
          ],
        },
      },
      {
        path: 'items[0].record.facts.recharge.extra',
        doc: {
          ...doc,
          items: [
            { ...item, record: { ...record, facts: { recharge: { paid: '1', extra: 1 } } } },
          ],
        },
      },
    ]
    for (const entry of cases) {
      expect(paths(inspectImportText(text(entry.doc), 'administrator'))).toContain(entry.path)
    }
  })

  it('拒绝空名称、超长名称和非十进制金额', () => {
    const doc = administratorDoc()
    const item = (doc.items as unknown[])[0] as Record<string, unknown>
    const record = item.record as Record<string, unknown>
    const withFacts = (facts: unknown) => ({
      ...doc,
      items: [{ ...item, record: { ...record, facts } }],
    })
    expect(
      paths(
        inspectImportText(
          text(withFacts({ declared_models: [{ name: ' ' }] })),
          'administrator',
        ),
      ),
    ).toContain('items[0].record.facts.declared_models[0].name')
    expect(
      paths(
        inspectImportText(
          text({ ...doc, items: [{ ...item, record: { ...record, name: '汉'.repeat(201) } }] }),
          'administrator',
        ),
      ),
    ).toContain('items[0].record.name')
    for (const price of [0.25, '-1', '1.1234567890123', 'x']) {
      const result = inspectImportText(
        text(withFacts({ declared_models: [{ name: 'm', price }] })),
        'administrator',
      )
      expect(result.ok, String(price)).toBe(false)
    }
  })

  it('声明模型和分组超过上限时阻断', () => {
    const doc = administratorDoc()
    const item = (doc.items as unknown[])[0] as Record<string, unknown>
    const record = item.record as Record<string, unknown>
    const models = Array.from({ length: 501 }, (_, index) => ({ name: `m${index}` }))
    const groups = Array.from({ length: 101 }, (_, index) => ({ key: `g${index}` }))
    expect(
      inspectImportText(
        text({ ...doc, items: [{ ...item, record: { ...record, facts: { declared_models: models } } }] }),
        'administrator',
      ).ok,
    ).toBe(false)
    expect(
      inspectImportText(
        text({ ...doc, items: [{ ...item, record: { ...record, facts: { groups } } }] }),
        'administrator',
      ).ok,
    ).toBe(false)
  })

  it('NewAPI 的数字字段必须是 JSON 数字，quota_type 只接受 0/1', () => {
    const make = (model: Record<string, unknown>) => ({
      operation_id: 'n3',
      captured_at: '2026-12-01T00:00:00Z',
      status: 'success',
      items: [
        {
          stable_id: 'n',
          detail_url: 'https://fiction.example.test/api/pricing',
          record: {
            kind: 'original_new_api',
            name: '原站',
            pricing: { success: true, data: [{ model_name: 'm', ...model }] },
          },
        },
      ],
    })
    expect(inspectImportText(text(make({ model_price: '0.25' })), 'original_new_api').ok).toBe(false)
    expect(inspectImportText(text(make({ quota_type: 2 })), 'original_new_api').ok).toBe(false)
    expect(
      inspectImportText(
        text(make({ model_price: 0.25, quota_type: 1 })),
        'original_new_api',
      ).ok,
    ).toBe(true)
  })

  it('NewAPI 分组倍率必须是数字，名称必须是文本', () => {
    const doc = (group_ratio: unknown, group_names: unknown) => ({
      operation_id: 'n4',
      captured_at: '2026-12-01T00:00:00Z',
      status: 'success',
      items: [
        {
          stable_id: 'n',
          detail_url: 'https://fiction.example.test/api/pricing',
          record: {
            kind: 'original_new_api',
            name: '原站',
            pricing: { success: true, group_ratio, group_names },
          },
        },
      ],
    })
    expect(inspectImportText(text(doc({ default: '2' }, {})), 'original_new_api').ok).toBe(false)
    expect(inspectImportText(text(doc({}, { default: 2 })), 'original_new_api').ok).toBe(false)
    expect(inspectImportText(text(doc({ default: 2 }, { default: '默认' })), 'original_new_api').ok).toBe(true)
  })

  it('缺少官网时提示 unconfirmed.invalid 占位，不补默认值', () => {
    const doc = administratorDoc()
    const item = (doc.items as unknown[])[0] as Record<string, unknown>
    const record = item.record as Record<string, unknown>
    const result = inspectImportText(
      text({ ...doc, items: [{ ...item, record: { ...record, website_url: undefined } }] }),
      'administrator',
    )
    expect(result.ok).toBe(true)
    expect(result.warnings.some((entry) => entry.message.includes('unconfirmed.invalid'))).toBe(true)
  })

  it('回执只有来源与操作号都一致才匹配', () => {
    const receipt = { source_id: 'administrator_one', operation_id: 'import_one' }
    expect(receiptMatchesOperation(receipt, 'administrator_one', 'import_one')).toBe(true)
    expect(receiptMatchesOperation(receipt, 'administrator_one', 'other')).toBe(false)
    expect(receiptMatchesOperation(receipt, 'other', 'import_one')).toBe(false)
    expect(receiptMatchesOperation(null, 'administrator_one', 'import_one')).toBe(false)
  })

  it('每种来源的示例都能通过本地检查', () => {
    for (const kind of ['price_ai', 'veridrop', 'original_new_api', 'administrator'] as const) {
      const result = inspectImportText(importTemplate(kind), kind)
      expect(result.ok, kind).toBe(true)
    }
  })

  it('生成的操作号符合服务端格式', () => {
    for (let index = 0; index < 20; index++) {
      expect(isUsableImportOperationId(newImportOperationId())).toBe(true)
    }
    expect(isUsableImportOperationId(newImportOperationId('Bad Prefix'))).toBe(true)
    expect(formatImportBytes(2048)).toBe('2.0 KiB')
  })
})

describe('回执校验', () => {
  function validReceipt(overrides: Record<string, unknown> = {}) {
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

  const expected = {
    sourceId: 'administrator_one',
    operationId: 'import_one',
    sourceKind: 'administrator' as const,
  }

  it('接受完整且匹配的成功回执，并丢弃额外字段', () => {
    const result = validateSourceReceipt(validReceipt({ extra: true }), expected)
    expect(result.ok).toBe(true)
    if (!result.ok) return
    expect(result.receipt.snapshots).toEqual([
      { site_id: 's1', snapshot_id: 'n1', review_required: false },
    ])
    expect('extra' in result.receipt).toBe(false)
  })

  it('拒绝缺失、来源/操作号/类型不一致、未知状态和非法字段', () => {
    const cases: [string, unknown][] = [
      ['null', null],
      ['数组', []],
      ['缺少来源', validReceipt({ source_id: undefined })],
      ['来源不一致', validReceipt({ source_id: 'other_source' })],
      ['操作号不一致', validReceipt({ operation_id: 'import_two' })],
      ['操作号格式', validReceipt({ operation_id: 'Bad' })],
      ['来源类型不一致', validReceipt({ source_kind: 'price_ai' })],
      ['未知状态', validReceipt({ status: 'done' })],
      ['非法时间', validReceipt({ captured_at: '2026-13-01T00:00:00Z' })],
      ['未知许可', validReceipt({ permission: 'nope' })],
      ['许可依据过长', validReceipt({ permission_reference: 'x'.repeat(201) })],
      ['server_fetch', validReceipt({ acquisition: 'server_fetch' })],
      ['快照非数组', validReceipt({ snapshots: {} })],
      ['快照缺字段', validReceipt({ snapshots: [{ site_id: 's', review_required: false }] })],
      [
        '快照复核标记类型',
        validReceipt({ snapshots: [{ site_id: 's', snapshot_id: 'n', review_required: 'no' }] }),
      ],
      ['成功无快照', validReceipt({ snapshots: [] })],
      ['成功缺许可', validReceipt({ permission: 'missing' })],
      ['失败带快照', validReceipt({ status: 'failed' })],
    ]
    for (const [label, raw] of cases) {
      expect(validateSourceReceipt(raw, expected).ok, label).toBe(false)
    }
  })

  it('固定路径刷新的 server_fetch 回执需要显式声明获取方式，默认仍是管理员导入', () => {
    const serverFetch = validReceipt({
      source_id: 'approved_origin',
      operation_id: 'refresh_1',
      source_kind: 'original_new_api',
      acquisition: 'server_fetch',
    })
    const serverExpectation = {
      sourceId: 'approved_origin',
      operationId: 'refresh_1',
      sourceKind: 'original_new_api' as const,
      acquisition: 'server_fetch' as const,
    }
    const accepted = validateSourceReceipt(serverFetch, serverExpectation)
    expect(accepted.ok).toBe(true)
    if (accepted.ok) expect(accepted.receipt.acquisition).toBe('server_fetch')

    // 不显式声明时仍按管理员结构化导入校验，不能放松导入合同。
    expect(
      validateSourceReceipt(serverFetch, {
        sourceId: 'approved_origin',
        operationId: 'refresh_1',
        sourceKind: 'original_new_api',
      }).ok,
    ).toBe(false)
    // 显式要求 server_fetch 时，管理员导入回执同样不符。
    expect(
      validateSourceReceipt(
        validReceipt({
          source_id: 'approved_origin',
          operation_id: 'refresh_1',
          source_kind: 'original_new_api',
        }),
        serverExpectation,
      ).ok,
    ).toBe(false)
  })

  it('拒绝超过 100 个快照和超长快照标识', () => {
    const many = Array.from({ length: MAX_RECEIPT_SNAPSHOTS + 1 }, (_, index) => ({
      site_id: `s${index}`,
      snapshot_id: `n${index}`,
      review_required: false,
    }))
    expect(validateSourceReceipt(validReceipt({ snapshots: many }), expected).ok).toBe(false)
    expect(
      validateSourceReceipt(
        validReceipt({
          snapshots: [{ site_id: 's'.repeat(501), snapshot_id: 'n', review_required: false }],
        }),
        expected,
      ).ok,
    ).toBe(false)
  })

  it('GET 信封接受 null 与历史记录，拒绝坏结构、错误来源和非成功 last_success', () => {
    expect(validateReceiptsEnvelope({ latest: null, last_success: null }, 'administrator_one').ok).toBe(
      true,
    )
    expect(
      validateReceiptsEnvelope(
        { latest: validReceipt(), last_success: validReceipt({ operation_id: 'import_zero' }) },
        'administrator_one',
      ).ok,
    ).toBe(true)
    expect(validateReceiptsEnvelope(null, 'administrator_one').ok).toBe(false)
    expect(validateReceiptsEnvelope({}, 'administrator_one').ok).toBe(false)
    expect(
      validateReceiptsEnvelope(
        { latest: validReceipt({ source_id: 'other_source' }), last_success: null },
        'administrator_one',
      ).ok,
    ).toBe(false)
    expect(
      validateReceiptsEnvelope(
        {
          latest: validReceipt({ status: 'failed', snapshots: [] }),
          last_success: validReceipt({ status: 'failed', snapshots: [] }),
        },
        'administrator_one',
      ).ok,
    ).toBe(false)
    expect(
      validateReceiptsEnvelope({ latest: null, last_success: validReceipt() }, 'administrator_one').ok,
    ).toBe(false)
  })
})
