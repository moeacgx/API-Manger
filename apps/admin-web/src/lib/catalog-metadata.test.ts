import { describe, expect, it } from 'vitest'
import {
  DISPLAY_NAME_MAX_CHARS,
  ICON_MAX_BYTES,
  METADATA_REQUEST_MAX_BYTES,
  base64Bytes,
  buildIconPayload,
  displayNameMessage,
  formatByteSize,
  iconModeText,
  metadataBodyBytes,
  normalizeDisplayName,
  parseMetadataReceipt,
} from './catalog-metadata'

const PNG_BASE64 = 'iVBORw0KGgo='

function receipt(overrides: Record<string, unknown> = {}) {
  return {
    id: 's1',
    kind: 'site',
    version: 3,
    display_name: '星云样例站',
    icon_mode: 'automatic',
    ...overrides,
  }
}

describe('目录资料：显示名称规则', () => {
  it('去掉首尾空白后接受 1–80 个 Unicode 字符', () => {
    expect(normalizeDisplayName('  星云样例站  ')).toEqual({ ok: true, value: '星云样例站' })
    expect(normalizeDisplayName('中'.repeat(DISPLAY_NAME_MAX_CHARS))).toMatchObject({ ok: true })
    // 4 字节字符也按码点计数：80 个 emoji 正好 80 字符、320 字节。
    expect(normalizeDisplayName('😀'.repeat(DISPLAY_NAME_MAX_CHARS))).toMatchObject({ ok: true })
  })

  it('原值里的控制字符先拒绝：首尾换行或制表符不能靠裁剪变成可发送名称', () => {
    // 后端 metadata_name 先拒绝控制字符、再 trim；首尾的 \n / \t 同样非法，
    // 不能因为裁剪后看起来正常就发给服务端。
    for (const raw of [
      '\n星云样例站',
      '星云样例站\n',
      '\t星云样例站',
      '星云样例站\t',
      '\r\n星云样例站',
      '星云样例站\r\n',
      '\u0000星云样例站',
      '\u007f星云样例站',
      '\n',
      '\t',
      '\r\n',
    ]) {
      expect(normalizeDisplayName(raw)).toEqual({ ok: false, reason: 'control' })
    }
  })

  it('普通首尾空白仍可裁剪，不会把空白带进请求体', () => {
    expect(normalizeDisplayName('  星云样例站　 ')).toEqual({
      ok: true,
      value: '星云样例站',
    })
  })

  it('按 Rust 的空白集合裁剪：U+FEFF 不是空白，保留在名称里', () => {
    // JS 的 trim() 会去掉 U+FEFF，Rust 的 trim()（White_Space）不会。
    // 两边必须一致，否则服务端存下的带 BOM 名称会在回执校验时被误判为未归一化。
    expect(normalizeDisplayName('﻿星云样例站')).toEqual({
      ok: true,
      value: '﻿星云样例站',
    })
    expect(normalizeDisplayName('﻿')).toEqual({ ok: true, value: '﻿' })
  })

  it('拒绝空值、81 个字符、控制字符和非文本', () => {
    expect(normalizeDisplayName('   ')).toEqual({ ok: false, reason: 'empty' })
    expect(normalizeDisplayName(42)).toEqual({ ok: false, reason: 'missing' })
    expect(normalizeDisplayName('中'.repeat(DISPLAY_NAME_MAX_CHARS + 1))).toEqual({
      ok: false,
      reason: 'too_long',
    })
    expect(normalizeDisplayName('第一行\n第二行')).toEqual({ ok: false, reason: 'control' })
    expect(normalizeDisplayName('带制表符\t的名字')).toEqual({ ok: false, reason: 'control' })
  })

  it('每个拒绝原因都有可读说明', () => {
    for (const reason of ['missing', 'empty', 'too_long', 'too_many_bytes', 'control'] as const) {
      expect(displayNameMessage(reason).length).toBeGreaterThan(0)
    }
    expect(displayNameMessage('too_long')).toContain(String(DISPLAY_NAME_MAX_CHARS))
  })
})

describe('目录资料：图标输入白名单', () => {
  it('省略图标表示保留当前；自动模式不需要内容', () => {
    expect(buildIconPayload('site', undefined)).toEqual({ ok: true, payload: null })
    expect(buildIconPayload('site', { mode: 'automatic' })).toEqual({
      ok: true,
      payload: { mode: 'automatic' },
    })
  })

  it('只站点可以设置图标', () => {
    const result = buildIconPayload('group', { mode: 'automatic' })
    expect(result).toEqual({ ok: false, message: expect.stringContaining('只有站点') })
    expect(buildIconPayload('line', { mode: 'custom', media_type: 'image/png', content_base64: PNG_BASE64 })).toMatchObject({
      ok: false,
    })
  })

  it('自定义图标只接受带填充的标准 base64，并限制解码后大小', () => {
    expect(
      buildIconPayload('site', {
        mode: 'custom',
        media_type: 'image/png',
        content_base64: PNG_BASE64,
      }),
    ).toEqual({
      ok: true,
      payload: { mode: 'custom', media_type: 'image/png', content_base64: PNG_BASE64 },
    })

    // 不带填充（URL 安全风格）与 data URL 都不接受。
    expect(
      buildIconPayload('site', {
        mode: 'custom',
        media_type: 'image/png',
        content_base64: 'iVBORw0KGgo',
      }),
    ).toMatchObject({ ok: false })
    expect(
      buildIconPayload('site', {
        mode: 'custom',
        media_type: 'image/png',
        content_base64: `data:image/png;base64,${PNG_BASE64}`,
      }),
    ).toEqual({ ok: false, message: expect.stringContaining('data URL') })

    // 超出 262,144 字节的 base64 在发送前就被拒绝。
    const oversized = 'A'.repeat(Math.ceil(ICON_MAX_BYTES / 3) * 4 + 4)
    expect(
      buildIconPayload('site', {
        mode: 'custom',
        media_type: 'image/png',
        content_base64: oversized,
      }),
    ).toEqual({ ok: false, message: expect.stringContaining('超过') })

    expect(
      buildIconPayload('site', { mode: 'custom', media_type: 'image/gif', content_base64: PNG_BASE64 }),
    ).toMatchObject({ ok: false })
  })

  it('只按长度算 base64 字节数，格式不对返回 null', () => {
    expect(base64Bytes(PNG_BASE64)).toBe(8)
    expect(base64Bytes('AAAA')).toBe(3)
    expect(base64Bytes('AAA=')).toBe(2)
    expect(base64Bytes('AA==')).toBe(1)
    expect(base64Bytes('')).toBeNull()
    expect(base64Bytes('AAA')).toBeNull()
    expect(base64Bytes('AA-_')).toBeNull()
    expect(base64Bytes('AA A')).toBeNull()
    expect(base64Bytes('====')).toBeNull()
  })
})

describe('目录资料：回执白名单与作用域', () => {
  it('接受目标、作用域、版本与名称都一致的站点回执', () => {
    expect(parseMetadataReceipt(receipt(), { kind: 'site', id: 's1' })).toEqual({
      ok: true,
      value: { id: 's1', kind: 'site', version: 3, display_name: '星云样例站', icon_mode: 'automatic' },
    })
  })

  it('错对象、错类型、错版本一律不采信', () => {
    expect(parseMetadataReceipt(receipt({ id: 's2' }), { kind: 'site', id: 's1' })).toEqual({
      ok: false,
      message: expect.stringContaining('实体标识'),
    })
    expect(parseMetadataReceipt(receipt({ kind: 'group' }), { kind: 'site', id: 's1' })).toEqual({
      ok: false,
      message: expect.stringContaining('实体类型'),
    })
    for (const version of [0, -1, 1.5, '3', null, undefined]) {
      expect(parseMetadataReceipt(receipt({ version }), { kind: 'site', id: 's1' })).toMatchObject({
        ok: false,
      })
    }
  })

  it('站点必须带图标模式，分组和线路必须不带', () => {
    expect(parseMetadataReceipt(receipt({ icon_mode: undefined }), { kind: 'site', id: 's1' })).toEqual({
      ok: false,
      message: expect.stringContaining('图标模式'),
    })
    expect(parseMetadataReceipt(receipt({ icon_mode: 'manual' }), { kind: 'site', id: 's1' })).toEqual({
      ok: false,
      message: expect.stringContaining('图标模式'),
    })
    expect(
      parseMetadataReceipt(receipt({ kind: 'group', id: 'g1', icon_mode: undefined }), {
        kind: 'group',
        id: 'g1',
      }),
    ).toEqual({
      ok: true,
      value: { id: 'g1', kind: 'group', version: 3, display_name: '星云样例站' },
    })
    expect(
      parseMetadataReceipt(receipt({ kind: 'group', id: 'g1' }), { kind: 'group', id: 'g1' }),
    ).toEqual({ ok: false, message: expect.stringContaining('图标字段') })
  })

  it('名称必须是已归一化的普通文本', () => {
    expect(parseMetadataReceipt(receipt({ display_name: ' 带空格 ' }), { kind: 'site', id: 's1' })).toMatchObject({
      ok: false,
    })
    expect(parseMetadataReceipt(receipt({ display_name: '' }), { kind: 'site', id: 's1' })).toMatchObject({
      ok: false,
    })
    expect(parseMetadataReceipt(receipt({ display_name: 'a\nb' }), { kind: 'site', id: 's1' })).toMatchObject({
      ok: false,
    })
    // 首尾控制字符也是原文不合法，不能裁剪后放行。
    expect(
      parseMetadataReceipt(receipt({ display_name: '\n星云样例站' }), { kind: 'site', id: 's1' }),
    ).toMatchObject({ ok: false })
  })

  it('回执名称按同一空白集合判断：带 U+FEFF 的名称可以采信', () => {
    // Rust 不会裁剪 U+FEFF，服务端可能原样存下；前端不能把它当成“未归一化”而拒绝整份回执。
    const stored = '﻿星云样例站'
    expect(parseMetadataReceipt(receipt({ display_name: stored }), { kind: 'site', id: 's1' })).toEqual({
      ok: true,
      value: { id: 's1', kind: 'site', version: 3, display_name: stored, icon_mode: 'automatic' },
    })
  })

  it('提交后的回执必须反映本次请求的名称与图标模式', () => {
    const submitted = { display_name: '我的新名字', icon_mode: 'automatic' as const, expected_version: 3 }
    expect(
      parseMetadataReceipt(receipt({ display_name: '我的新名字' }), {
        kind: 'site',
        id: 's1',
        submitted,
      }),
    ).toMatchObject({ ok: true })

    // 服务端回显了别人的名字：不能当作这次保存成功。
    expect(
      parseMetadataReceipt(receipt({ display_name: '别人的名字' }), {
        kind: 'site',
        id: 's1',
        submitted,
      }),
    ).toEqual({ ok: false, message: expect.stringContaining('显示名称') })

    // 请求上传自定义图标，回执却仍是自动：同样不采信。
    expect(
      parseMetadataReceipt(receipt({ display_name: '我的新名字', icon_mode: 'automatic' }), {
        kind: 'site',
        id: 's1',
        submitted: { display_name: '我的新名字', icon_mode: 'custom', expected_version: 3 },
      }),
    ).toEqual({ ok: false, message: expect.stringContaining('图标模式') })
  })

  it('提交回执的版本只能是本次 expected 或安全的 expected+1', () => {
    const submitted = {
      display_name: '我的新名字',
      icon_mode: 'automatic' as const,
      expected_version: 3,
    }
    const withVersion = (version: number) =>
      parseMetadataReceipt(receipt({ display_name: '我的新名字', version }), {
        kind: 'site',
        id: 's1',
        submitted,
      })

    // 无改动返回原版本，实际变更返回原版本加一；两者都可能是本次写入的回执。
    expect(withVersion(3)).toMatchObject({ ok: true })
    expect(withVersion(4)).toMatchObject({ ok: true })
    // 版本倒退或跨版本跳跃都不能证明本次写入已经提交。
    expect(withVersion(2)).toEqual({ ok: false, message: expect.stringContaining('版本') })
    expect(withVersion(5)).toEqual({ ok: false, message: expect.stringContaining('版本') })
  })

  it('安全整数上限不再加一：expected 为上限时只接受同版本', () => {
    const max = Number.MAX_SAFE_INTEGER
    const submitted = {
      display_name: '我的新名字',
      icon_mode: 'automatic' as const,
      expected_version: max,
    }
    expect(
      parseMetadataReceipt(receipt({ display_name: '我的新名字', version: max }), {
        kind: 'site',
        id: 's1',
        submitted,
      }),
    ).toMatchObject({ ok: true })
    // expected+1 已不是安全整数，回执本身也不该被采信。
    expect(
      parseMetadataReceipt(receipt({ display_name: '我的新名字', version: max + 1 }), {
        kind: 'site',
        id: 's1',
        submitted,
      }),
    ).toMatchObject({ ok: false })

    const belowMax = { ...submitted, expected_version: max - 1 }
    expect(
      parseMetadataReceipt(receipt({ display_name: '我的新名字', version: max }), {
        kind: 'site',
        id: 's1',
        submitted: belowMax,
      }),
    ).toMatchObject({ ok: true })
  })

  it('回执不是对象时直接拒绝', () => {
    for (const raw of [null, 'text', 42, []]) {
      expect(parseMetadataReceipt(raw, { kind: 'site', id: 's1' })).toMatchObject({ ok: false })
    }
  })
})

describe('目录资料：请求体与展示辅助', () => {
  it('请求体按 UTF-8 计字节，用于发送前的大小上限', () => {
    expect(metadataBodyBytes({ display_name: '中文' })).toBeGreaterThan(0)
    expect(metadataBodyBytes({ display_name: '中' })).toBe(metadataBodyBytes({ display_name: 'A' }) + 2)
    expect(METADATA_REQUEST_MAX_BYTES).toBeGreaterThan(ICON_MAX_BYTES)
  })

  it('图标模式与文件大小的说明文字', () => {
    expect(iconModeText('custom')).toContain('本机')
    expect(iconModeText('automatic')).toContain('自动')
    expect(formatByteSize(512)).toBe('512 字节')
    expect(formatByteSize(2048)).toBe('2 KiB')
    expect(formatByteSize(3 * 1024 * 1024)).toBe('3.0 MiB')
  })
})
