import { normalizeDisplayName, utf8Bytes } from '@/lib/catalog-metadata'

// 手动新增分组 / 模型线路的纯规则：稳定键、请求体与 201 回执白名单。
// 与后端合同 docs/catalog-manual-create.md（交付提交 00c38424）逐项对齐。
// 这里不发请求、不抛 CatalogApiError：规则以结果对象返回，由 API 层转成错误。

export const STABLE_KEY_MAX_BYTES = 200
export const MANUAL_CREATE_MAX_BYTES = 4096
export const MAX_PARENT_VERSION = Number.MAX_SAFE_INTEGER

export type ManualKind = 'group' | 'line'

/** 控制字符：C0、DEL 与 C1，与 Rust char::is_control 相同。 */
const CONTROL_CHARS = /\p{Cc}/u
/** 首尾 Unicode White_Space，与 Rust str::trim 相同；不含 JS trim 额外去掉的 U+FEFF。 */
const EDGE_WHITESPACE = /^\p{White_Space}|\p{White_Space}$/u
/** 孤立代理项无法编码成合法 UTF-8，服务端的 JSON 解析会拒绝。 */
const LONE_SURROGATE = /[\ud800-\udbff](?![\udc00-\udfff])|(?<![\ud800-\udbff])[\udc00-\udfff]/

export type StableKeyReason =
  | 'missing'
  | 'empty'
  | 'control'
  | 'edge_space'
  | 'malformed'
  | 'too_many_bytes'

export type StableKeyResult = { ok: true; value: string } | { ok: false; reason: StableKeyReason }

/**
 * 稳定键：非空、至多 200 UTF-8 字节、无控制字符、无首尾空白。
 * 原样保留大小写、命名空间与内部空格：不 trim、不转小写、不做 Unicode 归一化。
 */
export function validateStableKey(raw: unknown): StableKeyResult {
  if (typeof raw !== 'string') return { ok: false, reason: 'missing' }
  if (raw === '') return { ok: false, reason: 'empty' }
  if (CONTROL_CHARS.test(raw)) return { ok: false, reason: 'control' }
  if (LONE_SURROGATE.test(raw)) return { ok: false, reason: 'malformed' }
  if (EDGE_WHITESPACE.test(raw)) return { ok: false, reason: 'edge_space' }
  if (utf8Bytes(raw) > STABLE_KEY_MAX_BYTES) return { ok: false, reason: 'too_many_bytes' }
  return { ok: true, value: raw }
}

export function stableKeyMessage(reason: StableKeyReason): string {
  switch (reason) {
    case 'missing':
      return '稳定键必须是文本。'
    case 'empty':
      return '请填写稳定键。'
    case 'control':
      return '稳定键不能包含换行或其它控制字符。'
    case 'edge_space':
      return '稳定键首尾不能有空白；内部空格会原样保留。'
    case 'malformed':
      return '稳定键含有无法编码的字符。'
    case 'too_many_bytes':
      return `稳定键最多 ${STABLE_KEY_MAX_BYTES} 字节（当前写法太长）。`
  }
}

/** 父级资料版本：1..=2^53-1 的安全整数；缺失、0、小数、字符串都不是可用版本。 */
export function isUsableParentVersion(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 1
}

/** 请求体只有这三项；不带授权、报价、描述、标签或上架。 */
export interface ManualCreateBody {
  expected_parent_version: number
  stable_key: string
  display_name: string
}

export type ManualBodyResult = { ok: true; body: ManualCreateBody } | { ok: false; message: string }

export function buildManualCreateBody(input: {
  expected_parent_version: unknown
  stable_key: unknown
  display_name: unknown
}): ManualBodyResult {
  if (!isUsableParentVersion(input.expected_parent_version)) {
    return { ok: false, message: '缺少可用的父级版本，已阻止提交；请重新读取后再试。' }
  }
  const key = validateStableKey(input.stable_key)
  if (!key.ok) return { ok: false, message: stableKeyMessage(key.reason) }
  const name = normalizeDisplayName(input.display_name)
  if (!name.ok) return { ok: false, message: nameMessage(name.reason) }
  const body: ManualCreateBody = {
    expected_parent_version: input.expected_parent_version,
    stable_key: key.value,
    display_name: name.value,
  }
  if (utf8Bytes(JSON.stringify(body)) > MANUAL_CREATE_MAX_BYTES) {
    return { ok: false, message: `请求超过 ${MANUAL_CREATE_MAX_BYTES} 字节上限，已阻止发送。` }
  }
  return { ok: true, body }
}

function nameMessage(reason: 'missing' | 'empty' | 'too_long' | 'too_many_bytes' | 'control'): string {
  switch (reason) {
    case 'missing':
      return '显示名称必须是文本。'
    case 'empty':
      return '请填写显示名称。'
    case 'too_long':
      return '显示名称最多 80 个字符。'
    case 'too_many_bytes':
      return '显示名称最多 320 字节（当前写法太长）。'
    case 'control':
      return '显示名称不能包含换行或其它控制字符。'
  }
}

/** 201 回执：恰好八个字段；新对象初始 version=1、listed=false。 */
export interface ManualCreated {
  kind: ManualKind
  id: string
  parent_id: string
  parent_version: number
  stable_key: string
  display_name: string
  version: 1
  listed: false
}

export interface ManualCreateExpectation {
  kind: ManualKind
  /** 本次请求路径里的父级 ID；回执必须挂在这个父级下。 */
  parentId: string
  /** 本次实际发出的请求体快照。 */
  submitted: ManualCreateBody
}

export type ManualReceiptResult = { ok: true; value: ManualCreated } | { ok: false; message: string }

const RECEIPT_KEYS = [
  'display_name',
  'id',
  'kind',
  'listed',
  'parent_id',
  'parent_version',
  'stable_key',
  'version',
].join(',')

/**
 * 回执白名单：字段集合、类型、身份、精确父级、父版本、键、规范化名称、
 * version=1、listed=false 与提交快照都对得上，才算“已创建”。
 * 任何一项对不上都是结果未知：调用方必须保留草稿并先核对。
 */
export function parseManualCreateReceipt(
  raw: unknown,
  expected: ManualCreateExpectation,
): ManualReceiptResult {
  if (typeof raw !== 'object' || raw === null || Array.isArray(raw)) {
    return { ok: false, message: '回执不是对象。' }
  }
  const data = raw as Record<string, unknown>
  if (Object.keys(data).sort().join(',') !== RECEIPT_KEYS) {
    return { ok: false, message: '回执的字段集合不符合约定。' }
  }
  if (data.kind !== expected.kind) {
    return { ok: false, message: '回执的对象类型与本次新增不一致。' }
  }
  if (typeof data.id !== 'string' || data.id === '' || data.id === expected.parentId) {
    return { ok: false, message: '回执缺少新对象的标识。' }
  }
  if (data.parent_id !== expected.parentId) {
    return { ok: false, message: '回执的父级与本次选定的父级不一致。' }
  }
  if (!isUsableParentVersion(data.parent_version)) {
    return { ok: false, message: '回执缺少可用的父级版本。' }
  }
  if (data.parent_version !== expected.submitted.expected_parent_version) {
    return { ok: false, message: '回执的父级版本与本次提交不一致。' }
  }
  if (data.stable_key !== expected.submitted.stable_key) {
    return { ok: false, message: '回执的稳定键与本次提交不一致。' }
  }
  const name = normalizeDisplayName(data.display_name)
  if (!name.ok || name.value !== data.display_name) {
    return { ok: false, message: '回执的显示名称不符合规则。' }
  }
  if (name.value !== expected.submitted.display_name) {
    return { ok: false, message: '回执的显示名称与本次提交不一致。' }
  }
  if (data.version !== 1) return { ok: false, message: '新对象的版本应为 1。' }
  if (data.listed !== false) return { ok: false, message: '新对象必须是未上架状态。' }
  return {
    ok: true,
    value: {
      kind: expected.kind,
      id: data.id,
      parent_id: data.parent_id,
      parent_version: data.parent_version,
      stable_key: data.stable_key,
      display_name: name.value,
      version: 1,
      listed: false,
    },
  }
}
