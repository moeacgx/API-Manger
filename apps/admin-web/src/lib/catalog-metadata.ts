import type { CatalogMetadata, IconMode, MetadataKind } from '@/api/catalog'

// 目录资料编辑的纯规则：显示名称、图标输入、回执白名单与作用域。
//
// 这里不发请求、不抛 CatalogApiError：规则以结果对象返回，由 API 层转成错误，
// 由组合式函数和组件共用。这样同一条规则可以在单元测试里单独验证，
// 也不需要让纯规则反向依赖传输层。

export const DISPLAY_NAME_MAX_CHARS = 80
export const DISPLAY_NAME_MAX_BYTES = 320
export const ICON_MAX_BYTES = 262_144
export const METADATA_REQUEST_MAX_BYTES = 393_216
export const ICON_MEDIA_TYPES = ['image/png', 'image/jpeg'] as const

export type IconMediaType = (typeof ICON_MEDIA_TYPES)[number]

/** 控制字符：C0、DEL 与 C1。名称里出现任何一个都不是普通文本。 */
const CONTROL_CHARS = /[\p{Cc}]/u
/**
 * 与后端 `metadata_name` 的 `str::trim` 相同的空白集合（Unicode White_Space）。
 * JS 的 `trim()` 会额外去掉 U+FEFF，而 Rust 的 `trim()` 不会；两边必须用同一集合，
 * 否则“回执名称是否已归一化”的判断会和服务端不一致。
 */
const EDGE_WHITESPACE = /^[\p{White_Space}]+|[\p{White_Space}]+$/gu
/** 标准（非 URL 安全）base64：只允许 + 与 /，填充只在末尾。 */
const BASE64 = /^[A-Za-z0-9+/]*={0,2}$/

export function utf8Bytes(text: string): number {
  return new TextEncoder().encode(text).length
}

/** 只裁掉 Unicode White_Space，与后端 `str::trim` 保持同一集合。 */
export function trimDisplayName(value: string): string {
  return value.replace(EDGE_WHITESPACE, '')
}

export type DisplayNameReason = 'missing' | 'empty' | 'too_long' | 'too_many_bytes' | 'control'

export type DisplayNameResult =
  | { ok: true; value: string }
  | { ok: false; reason: DisplayNameReason }

/**
 * 显示名称：先按原值拒绝控制字符，再去首尾空白，要求 1–80 个 Unicode 字符、
 * 至多 320 UTF-8 字节的普通文本。按码点计数，不把代理对拆成半个字符。
 *
 * 顺序与后端 `metadata_name` 一致：控制字符检查发生在裁剪之前，
 * 首尾的换行或制表符不会被裁掉后冒充合法名称。
 */
export function normalizeDisplayName(raw: unknown): DisplayNameResult {
  if (typeof raw !== 'string') return { ok: false, reason: 'missing' }
  if (CONTROL_CHARS.test(raw)) return { ok: false, reason: 'control' }
  const value = trimDisplayName(raw)
  if (!value) return { ok: false, reason: 'empty' }
  if (Array.from(value).length > DISPLAY_NAME_MAX_CHARS) {
    return { ok: false, reason: 'too_long' }
  }
  if (utf8Bytes(value) > DISPLAY_NAME_MAX_BYTES) {
    return { ok: false, reason: 'too_many_bytes' }
  }
  return { ok: true, value }
}

export function displayNameMessage(reason: DisplayNameReason): string {
  switch (reason) {
    case 'missing':
      return '显示名称必须是文本。'
    case 'empty':
      return '请填写显示名称。'
    case 'too_long':
      return `显示名称最多 ${DISPLAY_NAME_MAX_CHARS} 个字符。`
    case 'too_many_bytes':
      return `显示名称最多 ${DISPLAY_NAME_MAX_BYTES} 字节（当前写法太长）。`
    case 'control':
      return '显示名称不能包含换行或其它控制字符。'
  }
}

/**
 * 标准 base64 解码后的字节数；格式不合法（缺填充、URL 安全字符、空白）时返回 null。
 * 只做长度计算，不解码内容，避免为了校验大小复制整张图片。
 */
export function base64Bytes(value: unknown): number | null {
  if (typeof value !== 'string' || value.length === 0) return null
  if (value.length % 4 !== 0) return null
  if (!BASE64.test(value)) return null
  const padding = value.endsWith('==') ? 2 : value.endsWith('=') ? 1 : 0
  const data = value.slice(0, value.length - padding)
  if (!data || data.includes('=')) return null
  const bytes = (value.length / 4) * 3 - padding
  return bytes > 0 ? bytes : null
}

export function isIconMediaType(value: unknown): value is IconMediaType {
  return typeof value === 'string' && (ICON_MEDIA_TYPES as readonly string[]).includes(value)
}

export type MetadataIconPayload =
  | { mode: 'automatic' }
  | { mode: 'custom'; media_type: IconMediaType; content_base64: string }

export type IconPayloadResult =
  | { ok: true; payload: MetadataIconPayload | null }
  | { ok: false; message: string }

/**
 * 图标输入白名单：省略即保留；只站点可传；自定义图标只接受本机 PNG/JPEG 的原始 base64，
 * 不接受任意 URL、data URL、零字节或超过上限的内容。
 */
export function buildIconPayload(kind: MetadataKind, icon: unknown): IconPayloadResult {
  if (icon === undefined || icon === null) return { ok: true, payload: null }
  if (kind !== 'site') {
    return { ok: false, message: '只有站点可以设置图标；分组和线路的资料只包含显示名称。' }
  }
  if (typeof icon !== 'object' || Array.isArray(icon)) {
    return { ok: false, message: '图标设置格式不正确。' }
  }
  const mode = (icon as { mode?: unknown }).mode
  if (mode === 'automatic') return { ok: true, payload: { mode: 'automatic' } }
  if (mode !== 'custom') {
    return { ok: false, message: '图标设置只能是“保留当前”“恢复自动”或“本机图片”。' }
  }
  const mediaType = (icon as { media_type?: unknown }).media_type
  if (!isIconMediaType(mediaType)) {
    return { ok: false, message: '图标只接受 image/png 或 image/jpeg。' }
  }
  const content = (icon as { content_base64?: unknown }).content_base64
  if (typeof content !== 'string' || !content) {
    return { ok: false, message: '图标内容必须是原始 base64 文本。' }
  }
  if (/^data:/i.test(content) || content.includes(',')) {
    return { ok: false, message: '图标只接受原始 base64，不接受 URL 或 data URL。' }
  }
  const bytes = base64Bytes(content)
  if (bytes === null) {
    return { ok: false, message: '图标内容不是带填充的标准 base64。' }
  }
  if (bytes > ICON_MAX_BYTES) {
    return { ok: false, message: `图片解码后 ${bytes} 字节，超过 ${ICON_MAX_BYTES} 字节上限。` }
  }
  return { ok: true, payload: { mode: 'custom', media_type: mediaType, content_base64: content } }
}

export function metadataBodyBytes(body: unknown): number {
  return utf8Bytes(JSON.stringify(body))
}

export interface MetadataExpectation {
  kind: MetadataKind
  /** 本次请求的实体 ID；回执必须是同一个对象。 */
  id: string
  /** 本次提交的内容；GET 时为 null，只校验回执结构与作用域。 */
  submitted?: {
    display_name: string
    icon_mode: IconMode | null
    /** 提交快照的版本；同步 PUT 的回执只能等于它或安全的它加一。 */
    expected_version: number
  } | null
}

/**
 * 同步 PUT 的回执版本只能是提交快照的版本（无改动）或它加一（实际变更）。
 * 版本倒退、跨版本跳跃，以及安全整数上限上的加一，都不能证明本次写入已经提交。
 */
function receiptVersionMatches(version: number, expectedVersion: number): boolean {
  if (!Number.isSafeInteger(expectedVersion) || expectedVersion <= 0) return false
  if (version === expectedVersion) return true
  return expectedVersion < Number.MAX_SAFE_INTEGER && version === expectedVersion + 1
}

export type MetadataParseResult =
  | { ok: true; value: CatalogMetadata }
  | { ok: false; message: string }

/**
 * 回执白名单：只接受目标、作用域、版本、名称与站点图标模式都对得上的 DTO。
 * 任何一项对不上都视为结果未知——调用方必须先重读，不能宣称上一次保存成功。
 */
export function parseMetadataReceipt(
  raw: unknown,
  expected: MetadataExpectation,
): MetadataParseResult {
  if (typeof raw !== 'object' || raw === null || Array.isArray(raw)) {
    return { ok: false, message: '回执不是对象。' }
  }
  const data = raw as Record<string, unknown>
  if (typeof data.id !== 'string' || data.id !== expected.id) {
    return { ok: false, message: '回执的实体标识与本次请求不一致。' }
  }
  if (data.kind !== expected.kind) {
    return { ok: false, message: '回执的实体类型与本次请求不一致。' }
  }
  if (
    typeof data.version !== 'number' ||
    !Number.isSafeInteger(data.version) ||
    data.version <= 0
  ) {
    return { ok: false, message: '回执缺少可用的正整数版本。' }
  }
  if (
    expected.submitted &&
    !receiptVersionMatches(data.version, expected.submitted.expected_version)
  ) {
    return { ok: false, message: '回执版本与本次提交不一致。' }
  }
  const name = normalizeDisplayName(data.display_name)
  if (!name.ok || name.value !== data.display_name) {
    return { ok: false, message: '回执的显示名称不符合规则。' }
  }

  let iconMode: IconMode | null = null
  if (data.icon_mode !== undefined) {
    if (expected.kind !== 'site') {
      return { ok: false, message: '分组或线路的回执不应带图标字段。' }
    }
    if (data.icon_mode !== 'automatic' && data.icon_mode !== 'custom') {
      return { ok: false, message: '回执的图标模式不在允许范围内。' }
    }
    iconMode = data.icon_mode
  } else if (expected.kind === 'site') {
    return { ok: false, message: '站点回执缺少图标模式。' }
  }

  if (expected.submitted) {
    if (name.value !== expected.submitted.display_name) {
      return { ok: false, message: '回执的显示名称与本次提交不一致。' }
    }
    if (
      expected.kind === 'site' &&
      expected.submitted.icon_mode !== null &&
      iconMode !== expected.submitted.icon_mode
    ) {
      return { ok: false, message: '回执的图标模式与本次提交不一致。' }
    }
  }

  const value: CatalogMetadata = {
    id: data.id,
    kind: expected.kind,
    version: data.version,
    display_name: name.value,
  }
  if (iconMode !== null) value.icon_mode = iconMode
  return { ok: true, value }
}

/** 站点图标模式的界面文案；分组与线路没有图标字段，调用方不要传 undefined 进来。 */
export function iconModeText(mode: IconMode | undefined): string {
  return mode === 'custom' ? '本机图片' : '自动（来源图标或站名首字）'
}

/** 图片大小的可读文本；只用于展示已选本机文件。 */
export function formatByteSize(bytes: number): string {
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`
  if (bytes >= 1024) return `${Math.ceil(bytes / 1024)} KiB`
  return `${bytes} 字节`
}
