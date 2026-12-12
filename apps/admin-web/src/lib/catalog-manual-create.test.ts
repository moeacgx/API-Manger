import { describe, expect, it } from 'vitest'
import {
  buildManualCreateBody,
  parseManualCreateReceipt,
  validateStableKey,
  MANUAL_CREATE_MAX_BYTES,
} from './catalog-manual-create'
import { utf8Bytes } from './catalog-metadata'

// 手动新增的纯规则：稳定键、请求体与 201 回执白名单，均按后端合同合成。

const body = { expected_parent_version: 3, stable_key: 'vendor/model-v2', display_name: '对话模型' }
const expectation = { kind: 'line' as const, parentId: 'g1', submitted: body }

function receipt(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    kind: 'line',
    id: 'l9',
    parent_id: 'g1',
    parent_version: 3,
    stable_key: 'vendor/model-v2',
    display_name: '对话模型',
    version: 1,
    listed: false,
    ...overrides,
  }
}

describe('稳定键', () => {
  it('原样保留大小写、命名空间与内部空格', () => {
    for (const key of ['vendor/model-v2', 'Vendor/Model V2', 'a  b', 'ns:Model.X', '中文键']) {
      expect(validateStableKey(key)).toEqual({ ok: true, value: key })
    }
  })

  it('拒绝空、非文本、控制字符与首尾空白', () => {
    expect(validateStableKey('')).toEqual({ ok: false, reason: 'empty' })
    expect(validateStableKey(undefined)).toEqual({ ok: false, reason: 'missing' })
    expect(validateStableKey(null)).toEqual({ ok: false, reason: 'missing' })
    for (const key of ['a\nb', '\ta', 'a\u0000', 'a\u007f', 'a\u0085b']) {
      expect(validateStableKey(key)).toEqual({ ok: false, reason: 'control' })
    }
    for (const key of [' a', 'a ', '　a', 'a ', ' ']) {
      expect(validateStableKey(key)).toEqual({ ok: false, reason: 'edge_space' })
    }
  })

  it('首尾空白集合与 Rust trim 一致：U+FEFF 不是空白，可以保留', () => {
    expect(validateStableKey('﻿a').ok).toBe(true)
  })

  it('200 UTF-8 字节边界，按字节而不是字符数', () => {
    expect(validateStableKey('a'.repeat(200)).ok).toBe(true)
    expect(validateStableKey('a'.repeat(201))).toEqual({ ok: false, reason: 'too_many_bytes' })
    expect(validateStableKey('中'.repeat(66)).ok).toBe(true)
    expect(validateStableKey('中'.repeat(67))).toEqual({ ok: false, reason: 'too_many_bytes' })
  })

  it('孤立代理项无法编码，拒绝发送', () => {
    expect(validateStableKey('a\ud800')).toEqual({ ok: false, reason: 'malformed' })
  })
})

describe('请求体', () => {
  it('只有三项严格字段，键原样、名称规范化', () => {
    const built = buildManualCreateBody({ ...body, display_name: '  对话模型  ' })
    expect(built.ok).toBe(true)
    if (!built.ok) return
    expect(Object.keys(built.body).sort()).toEqual([
      'display_name',
      'expected_parent_version',
      'stable_key',
    ])
    expect(built.body).toEqual(body)
  })

  it('名称先拒控制字符再裁剪：首尾换行或制表符不会被裁成合法名称', () => {
    for (const name of ['\t对话', '对话\n', '\r']) {
      expect(buildManualCreateBody({ ...body, display_name: name }).ok).toBe(false)
    }
    expect(buildManualCreateBody({ ...body, display_name: '   ' }).ok).toBe(false)
  })

  it('名称上限：80 个字符、320 字节', () => {
    expect(buildManualCreateBody({ ...body, display_name: '中'.repeat(80) }).ok).toBe(true)
    expect(buildManualCreateBody({ ...body, display_name: '中'.repeat(81) }).ok).toBe(false)
    expect(buildManualCreateBody({ ...body, display_name: '😀'.repeat(80) }).ok).toBe(true)
    expect(buildManualCreateBody({ ...body, display_name: '😀'.repeat(81) }).ok).toBe(false)
  })

  it('父级版本只接受 1 到 2^53-1 的安全整数', () => {
    for (const version of [1, 2, Number.MAX_SAFE_INTEGER]) {
      expect(buildManualCreateBody({ ...body, expected_parent_version: version }).ok).toBe(true)
    }
    for (const version of [0, -1, 1.5, NaN, Infinity, Number.MAX_SAFE_INTEGER + 1, '1', null, undefined]) {
      expect(buildManualCreateBody({ ...body, expected_parent_version: version }).ok).toBe(false)
    }
  })

  it('最大合法输入也远小于 4096 字节上限', () => {
    const built = buildManualCreateBody({
      expected_parent_version: Number.MAX_SAFE_INTEGER,
      stable_key: 'k'.repeat(200),
      display_name: '😀'.repeat(80),
    })
    expect(built.ok).toBe(true)
    if (built.ok) expect(utf8Bytes(JSON.stringify(built.body))).toBeLessThan(MANUAL_CREATE_MAX_BYTES)
  })
})

describe('201 回执白名单', () => {
  it('合同回执通过，并返回八个字段', () => {
    const parsed = parseManualCreateReceipt(receipt(), expectation)
    expect(parsed).toEqual({ ok: true, value: receipt() })
  })

  it('分组回执同样适用，父级是站点', () => {
    const submitted = { ...body, stable_key: 'dialogue-next' }
    const parsed = parseManualCreateReceipt(
      receipt({ kind: 'group', parent_id: 's1', stable_key: 'dialogue-next' }),
      { kind: 'group', parentId: 's1', submitted },
    )
    expect(parsed.ok).toBe(true)
  })

  it('字段多一个或少一个都不是合同回执', () => {
    expect(parseManualCreateReceipt({ ...receipt(), extra: 1 }, expectation).ok).toBe(false)
    const missing = receipt()
    delete missing.listed
    expect(parseManualCreateReceipt(missing, expectation).ok).toBe(false)
  })

  it.each([
    ['类型不符', { kind: 'group' }],
    ['身份为空', { id: '' }],
    ['身份冒充父级', { id: 'g1' }],
    ['父级不符', { parent_id: 'g2' }],
    ['父版本不符', { parent_version: 4 }],
    ['父版本不安全', { parent_version: Number.MAX_SAFE_INTEGER + 1 }],
    ['稳定键被改写', { stable_key: 'Vendor/model-v2' }],
    ['名称不一致', { display_name: '别的名称' }],
    ['名称未规范化', { display_name: ' 对话模型' }],
    ['版本不是 1', { version: 2 }],
    ['已上架', { listed: true }],
    ['上架字段不是布尔', { listed: 0 }],
  ])('%s 时不能宣告已创建', (_name, patch) => {
    expect(parseManualCreateReceipt(receipt(patch), expectation).ok).toBe(false)
  })

  it('非对象回执不能宣告已创建', () => {
    for (const raw of [null, undefined, 'created', 201, [receipt()]]) {
      expect(parseManualCreateReceipt(raw, expectation).ok).toBe(false)
    }
  })
})
