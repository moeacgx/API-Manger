import type {
  ImportFacts,
  ImportItem,
  ImportRecord,
  ImportRequest,
  NewApiModelInput,
  NewApiPricingInput,
  ReceiptStatus,
  SnapshotReceipt,
  SourceKind,
  SourceReceipt,
  SourceReceipts,
} from '@/api/sources'

// 结构化导入的本地检查：只把管理员明确提交的已获准资料整理成 ImportRequest。
// 服务端仍是权威；这里提前拦下编码、大小、类型、来源类型和字段形状错误，
// 避免把必然失败的批次发出去。这里不会访问任何 URL，也不接受凭据、
// 验证码或二次验证信息：URL 只做语法检查，未知字段一律拒绝。
//
// 与服务端的对应关系（contract: docs/public-site-discovery.md）：
// - 400/422 类错误（无法解析、类型错误、未知字段、操作号非法、超过 100 站、
//   非 success 带 items、请求体超过 1 MiB）在这里直接阻断。
// - 语义错误（字段长度、URL、重复稳定 ID、来源类型不匹配等）服务端会回
//   200 + invalid_data；这里也阻断，并在提示里说明服务端会整批拒绝。
// - 唯一放行的“可疑但合法”情形是 pricing.success=false：它本身就是一条
//   无效数据证据，服务端会记录 invalid_data 回执且不写目录。

export const MAX_IMPORT_BYTES = 1_048_576
export const MAX_IMPORT_ITEMS = 100
export const MAX_DECLARED_MODELS = 500
export const MAX_GROUPS = 100
export const MAX_STABLE_ID_BYTES = 500
export const MAX_URL_BYTES = 2048
export const MAX_RECEIPT_SNAPSHOTS = 100
export const MAX_RECEIPT_ID_BYTES = 500
export const MAX_RECEIPT_TEXT_BYTES = 200

export const IMPORT_STATUSES: readonly ReceiptStatus[] = [
  'success',
  'forbidden',
  'rate_limited',
  'missing_permission',
  'disabled',
  'invalid_data',
  'failed',
]

const OPERATION_ID = /^[a-z][a-z0-9_]{0,63}$/
const RFC3339 = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})(?:\.\d{1,9})?(?:Z|[+-](\d{2}):(\d{2}))$/
const DECIMAL = /^\d+(?:\.\d+)?$/
const LONE_SURROGATE = /[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/

const decoder = new TextEncoder()

export interface ImportIssue {
  path: string
  message: string
}

export interface ImportItemSummary {
  stableId: string
  kind: SourceKind
  name: string
  detailUrl: string
  websiteUrl: string | null
  modelCount: number
  groupCount: number
  ambiguous: boolean
}

export interface ImportSummary {
  operationId: string
  capturedAt: string
  status: ReceiptStatus
  itemCount: number
  items: ImportItemSummary[]
  modelCount: number
  groupCount: number
  bytes: number
}

export interface ImportValidation {
  ok: boolean
  errors: ImportIssue[]
  warnings: ImportIssue[]
  /** 交出去的实际请求体大小；无法构造请求时为原始文本大小。 */
  bytes: number
  request: ImportRequest | null
  summary: ImportSummary | null
}

export function isUsableImportOperationId(value: unknown): value is string {
  return typeof value === 'string' && OPERATION_ID.test(value)
}

export function byteLength(value: string): number {
  return decoder.encode(value).length
}

export function formatImportBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`
  return `${(bytes / 1024).toFixed(1)} KiB`
}

/** RFC 3339 且有明确时区；chrono 的 DateTime<Utc> 不接受缺时区或非法日期。 */
export function isRfc3339DateTime(value: unknown): value is string {
  if (typeof value !== 'string') return false
  const match = RFC3339.exec(value)
  if (!match) return false
  const year = Number(match[1])
  const month = Number(match[2])
  const day = Number(match[3])
  const hour = Number(match[4])
  const minute = Number(match[5])
  const second = Number(match[6])
  const offsetHour = match[7] === undefined ? 0 : Number(match[7])
  const offsetMinute = match[8] === undefined ? 0 : Number(match[8])
  if (month < 1 || month > 12 || day < 1 || hour > 23 || minute > 59 || second > 59) {
    return false
  }
  if (offsetHour > 23 || offsetMinute > 59) return false
  const leap = (year % 4 === 0 && year % 100 !== 0) || year % 400 === 0
  const days = [31, leap ? 29 : 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][month - 1]!
  return day <= days
}

/** 与 Rust validate_source_url 对齐：http(s)、带主机、无用户信息、无空白/反斜杠/@。 */
export function sourceUrlIssue(value: unknown): string | null {
  if (typeof value !== 'string' || value.length === 0) return '必须是字符串地址。'
  if (byteLength(value) > MAX_URL_BYTES) return '地址超过 2048 字节。'
  const scheme = /^([A-Za-z][A-Za-z0-9+.-]*):\/\//.exec(value)
  if (!scheme) return '必须是 http(s) 地址。'
  if (!['http', 'https'].includes(scheme[1]!.toLowerCase())) return '只接受 http(s) 地址。'
  const authority = value.slice(scheme[0].length).split(/[/?#]/)[0] ?? ''
  if (!authority || /\s/.test(authority) || authority.includes('\\') || authority.includes('@')) {
    return '地址包含不接受的主机段、空白或凭据。'
  }
  let parsed: URL
  try {
    parsed = new URL(value)
  } catch {
    return '地址无法解析。'
  }
  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return '只接受 http(s) 地址。'
  if (!parsed.hostname) return '地址缺少主机。'
  if (parsed.username !== '' || parsed.password !== '') return '地址不能携带用户信息或凭据。'
  return null
}

function validName(value: unknown): value is string {
  return typeof value === 'string' && value.trim() !== '' && [...value].length <= 200
}

function decimalIssue(value: string): string | null {
  if (!DECIMAL.test(value) || value.length > 40) return '必须是非负十进制字符串，最多 40 字符。'
  const fraction = value.includes('.') ? value.split('.')[1]!.length : 0
  if (fraction > 12) return '小数位不能超过 12 位。'
  return null
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function issue(errors: ImportIssue[], path: string, message: string) {
  errors.push({ path, message })
}

function unknownFields(
  value: Record<string, unknown>,
  allowed: readonly string[],
  path: string,
  errors: ImportIssue[],
) {
  for (const key of Object.keys(value)) {
    if (!allowed.includes(key)) {
      issue(errors, path === '' ? key : `${path}.${key}`, '不接受的字段；服务端会以类型错误拒绝。')
    }
  }
}

function optionalUrl(
  value: Record<string, unknown>,
  key: string,
  path: string,
  errors: ImportIssue[],
): string | undefined {
  const raw = value[key]
  if (raw === undefined || raw === null) return undefined
  if (typeof raw !== 'string') {
    issue(errors, `${path}.${key}`, '必须是字符串地址。')
    return undefined
  }
  const problem = sourceUrlIssue(raw)
  if (problem) issue(errors, `${path}.${key}`, problem)
  return raw
}

function optionalName(
  value: Record<string, unknown>,
  key: string,
  path: string,
  errors: ImportIssue[],
): string | undefined {
  const raw = value[key]
  if (raw === undefined || raw === null) return undefined
  if (!validName(raw)) {
    issue(errors, `${path}.${key}`, '必须是非空文本，最多 200 字符。')
    return undefined
  }
  return raw
}

function optionalDecimal(
  value: Record<string, unknown>,
  key: string,
  path: string,
  errors: ImportIssue[],
): string | undefined {
  const raw = value[key]
  if (raw === undefined || raw === null) return undefined
  if (typeof raw !== 'string') {
    issue(errors, `${path}.${key}`, '必须用十进制字符串表示；不要传数字。')
    return undefined
  }
  const problem = decimalIssue(raw)
  if (problem) issue(errors, `${path}.${key}`, problem)
  return raw
}

function readModels(
  raw: unknown,
  path: string,
  errors: ImportIssue[],
): number {
  if (raw === undefined || raw === null) return 0
  if (!Array.isArray(raw)) {
    issue(errors, path, '必须是数组。')
    return 0
  }
  if (raw.length > MAX_DECLARED_MODELS) {
    issue(errors, path, `最多 ${MAX_DECLARED_MODELS} 个声明模型；服务端会整批拒绝。`)
  }
  let count = 0
  raw.slice(0, MAX_DECLARED_MODELS).forEach((entry, index) => {
    const at = `${path}[${index}]`
    if (!isPlainObject(entry)) {
      issue(errors, at, '必须是对象。')
      return
    }
    count++
    unknownFields(
      entry,
      ['name', 'price', 'model_ratio', 'completion_ratio', 'billing_unit', 'currency', 'groups'],
      at,
      errors,
    )
    if (!validName(entry.name)) issue(errors, `${at}.name`, '必须是非空文本，最多 200 字符。')
    optionalDecimal(entry, 'price', at, errors)
    optionalDecimal(entry, 'model_ratio', at, errors)
    optionalDecimal(entry, 'completion_ratio', at, errors)
    optionalName(entry, 'billing_unit', at, errors)
    optionalName(entry, 'currency', at, errors)
    if (entry.groups !== undefined && entry.groups !== null) {
      if (!Array.isArray(entry.groups)) {
        issue(errors, `${at}.groups`, '必须是分组标识数组。')
      } else {
        if (entry.groups.length > MAX_GROUPS) {
          issue(errors, `${at}.groups`, `最多 ${MAX_GROUPS} 个分组标识。`)
        }
        entry.groups.slice(0, MAX_GROUPS).forEach((group, position) => {
          if (!validName(group)) {
            issue(errors, `${at}.groups[${position}]`, '必须是非空文本，最多 200 字符。')
          }
        })
      }
    }
  })
  return count
}

function validGroupDescription(value: unknown): value is string {
  return typeof value === 'string' && !value.includes('\0') && byteLength(value) <= 4096
}

function readGroups(raw: unknown, path: string, errors: ImportIssue[]): number {
  if (raw === undefined || raw === null) return 0
  if (!Array.isArray(raw)) {
    issue(errors, path, '必须是数组。')
    return 0
  }
  if (raw.length > MAX_GROUPS) issue(errors, path, `最多 ${MAX_GROUPS} 个分组。`)
  let count = 0
  raw.slice(0, MAX_GROUPS).forEach((entry, index) => {
    const at = `${path}[${index}]`
    if (!isPlainObject(entry)) {
      issue(errors, at, '必须是对象。')
      return
    }
    count++
    unknownFields(entry, ['key', 'name', 'description', 'desc', 'multiplier'], at, errors)
    if ('description' in entry && 'desc' in entry) {
      issue(errors, at, '分组描述只能填写 description 或 desc 其中一项。')
    }
    const field = 'description' in entry ? 'description' : 'desc'
    if (entry[field] != null && !validGroupDescription(entry[field])) {
      issue(errors, `${at}.${field}`, '分组描述必须是最多 4096 字节的文本，不能包含空字符。')
    }
    if (!validName(entry.key)) issue(errors, `${at}.key`, '必须是非空文本，最多 200 字符。')
    optionalName(entry, 'name', at, errors)
    optionalDecimal(entry, 'multiplier', at, errors)
  })
  return count
}

function readFacts(raw: unknown, path: string, errors: ImportIssue[]): ImportFacts | undefined {
  if (raw === undefined || raw === null) return undefined
  if (!isPlainObject(raw)) {
    issue(errors, path, '必须是对象。')
    return undefined
  }
  unknownFields(raw, ['category', 'declared_models', 'groups', 'recharge'], path, errors)
  const facts: ImportFacts = {}
  if (raw.category !== undefined && raw.category !== null) {
    if (!validName(raw.category)) {
      issue(errors, `${path}.category`, '必须是非空文本，最多 200 字符。')
    } else {
      facts.category = raw.category
    }
  }
  const models = readModels(raw.declared_models, `${path}.declared_models`, errors)
  if (models > 0) facts.declared_models = raw.declared_models as ImportFacts['declared_models']
  const groups = readGroups(raw.groups, `${path}.groups`, errors)
  if (groups > 0) facts.groups = raw.groups as ImportFacts['groups']
  if (raw.recharge !== undefined && raw.recharge !== null) {
    if (!isPlainObject(raw.recharge)) {
      issue(errors, `${path}.recharge`, '必须是对象。')
    } else {
      const recharge = raw.recharge
      unknownFields(recharge, ['paid', 'paid_currency', 'credited', 'credited_currency'], `${path}.recharge`, errors)
      optionalDecimal(recharge, 'paid', `${path}.recharge`, errors)
      optionalName(recharge, 'paid_currency', `${path}.recharge`, errors)
      optionalDecimal(recharge, 'credited', `${path}.recharge`, errors)
      optionalName(recharge, 'credited_currency', `${path}.recharge`, errors)
      facts.recharge = recharge as ImportFacts['recharge']
    }
  }
  return facts
}

function canonicalNewApiModel(entry: Record<string, unknown>): NewApiModelInput {
  const model: NewApiModelInput = {
    model_name: typeof entry.model_name === 'string' ? entry.model_name : '',
  }
  if (typeof entry.quota_type === 'number') model.quota_type = entry.quota_type
  for (const key of ['model_price', 'model_ratio', 'completion_ratio'] as const) {
    const value = entry[key]
    if (typeof value === 'number') model[key] = value
  }
  if (typeof entry.model_price_unit === 'string') model.model_price_unit = entry.model_price_unit
  if (Array.isArray(entry.enable_groups)) model.enable_groups = entry.enable_groups as string[]
  return model
}

function canonicalNewApiPricing(raw: Record<string, unknown>): NewApiPricingInput {
  const pricing: NewApiPricingInput = { success: raw.success === true }
  if (Array.isArray(raw.data)) {
    pricing.data = raw.data
      .slice(0, MAX_DECLARED_MODELS)
      .filter(isPlainObject)
      .map(canonicalNewApiModel)
  }
  if (isPlainObject(raw.group_ratio)) {
    const ratios: Record<string, number> = {}
    for (const [key, value] of Object.entries(raw.group_ratio)) {
      if (typeof value === 'number') ratios[key] = value
    }
    pricing.group_ratio = ratios
  }
  if (isPlainObject(raw.group_names)) {
    const names: Record<string, string> = {}
    for (const [key, value] of Object.entries(raw.group_names)) {
      if (typeof value === 'string') names[key] = value
    }
    pricing.group_names = names
  }
  if (isPlainObject(raw.usable_group)) {
    const descriptions: Record<string, string> = Object.create(null)
    for (const [key, value] of Object.entries(raw.usable_group)) {
      // 与公开采集使用相同的可选字段规则，异常备注不影响倍率导入。
      if (typeof value !== 'string') continue
      const description = value.trim()
      if (description && validGroupDescription(description)) descriptions[key] = description
    }
    if (Object.keys(descriptions).length) pricing.usable_group = descriptions
  }
  return pricing
}

function readNewApiPricing(
  raw: unknown,
  path: string,
  errors: ImportIssue[],
  warnings: ImportIssue[],
): NewApiPricingInput | null {
  if (!isPlainObject(raw)) {
    issue(errors, path, '必须是对象。')
    return null
  }
  if (typeof raw.success !== 'boolean') {
    issue(errors, `${path}.success`, '必须是布尔值。')
    return null
  }
  if (!raw.success) {
    warnings.push({
      path: `${path}.success`,
      message: 'success 为 false：服务端会记录 invalid_data 回执，整批不写目录。',
    })
  }
  if (raw.data !== undefined && raw.data !== null) {
    if (!Array.isArray(raw.data)) {
      issue(errors, `${path}.data`, '必须是数组。')
    } else {
      if (raw.data.length > MAX_DECLARED_MODELS) {
        issue(errors, `${path}.data`, `最多 ${MAX_DECLARED_MODELS} 个模型；服务端会整批拒绝。`)
      }
      raw.data.slice(0, MAX_DECLARED_MODELS).forEach((entry, index) => {
        const at = `${path}.data[${index}]`
        if (!isPlainObject(entry)) {
          issue(errors, at, '必须是对象。')
          return
        }
        // NewAPI 扩展字段在服务端解析时丢弃，这里不拒绝未知字段，也不保留它们。
        if (!validName(entry.model_name)) {
          issue(errors, `${at}.model_name`, '必须是非空文本，最多 200 字符。')
        }
        if (entry.quota_type !== undefined && entry.quota_type !== null) {
          if (
            typeof entry.quota_type !== 'number' ||
            !Number.isInteger(entry.quota_type) ||
            entry.quota_type < 0 ||
            entry.quota_type > 255
          ) {
            issue(errors, `${at}.quota_type`, '必须是 0–255 的整数。')
          } else if (entry.quota_type > 1) {
            issue(errors, `${at}.quota_type`, '只支持 0 或 1；其他值服务端会整批拒绝。')
          }
        }
        for (const key of ['model_price', 'model_ratio', 'completion_ratio'] as const) {
          const value = entry[key]
          if (value !== undefined && value !== null && (typeof value !== 'number' || !Number.isFinite(value))) {
            issue(errors, `${at}.${key}`, '必须是 JSON 数字；不要传字符串。')
          }
        }
        if (entry.model_price_unit !== undefined && entry.model_price_unit !== null) {
          if (!validName(entry.model_price_unit)) {
            issue(errors, `${at}.model_price_unit`, '必须是非空文本，最多 200 字符。')
          }
        }
        if (entry.enable_groups !== undefined && entry.enable_groups !== null) {
          if (!Array.isArray(entry.enable_groups)) {
            issue(errors, `${at}.enable_groups`, '必须是分组标识数组。')
          } else {
            if (entry.enable_groups.length > MAX_GROUPS) {
              issue(errors, `${at}.enable_groups`, `最多 ${MAX_GROUPS} 个分组标识。`)
            }
            entry.enable_groups.slice(0, MAX_GROUPS).forEach((group, position) => {
              if (!validName(group)) {
                issue(errors, `${at}.enable_groups[${position}]`, '必须是非空文本，最多 200 字符。')
              }
            })
          }
        }
      })
    }
  }
  for (const key of ['group_ratio', 'group_names'] as const) {
    const value = raw[key]
    if (value === undefined || value === null) continue
    if (!isPlainObject(value)) {
      issue(errors, `${path}.${key}`, '必须是以分组 code 为键的对象。')
      continue
    }
    for (const [code, item] of Object.entries(value)) {
      if (!validName(code)) {
        issue(errors, `${path}.${key}`, '分组 code 必须是非空文本，最多 200 字符。')
      }
      if (key === 'group_ratio') {
        if (typeof item !== 'number' || !Number.isFinite(item)) {
          issue(errors, `${path}.group_ratio.${code}`, '倍率必须是 JSON 数字。')
        }
      } else if (!validName(item)) {
        issue(errors, `${path}.group_names.${code}`, '分组名称必须是非空文本，最多 200 字符。')
      }
    }
  }
  return canonicalNewApiPricing(raw)
}

interface BuiltItem {
  value: ImportItem
  summary: ImportItemSummary
}

function buildItem(
  raw: unknown,
  index: number,
  expectedKind: SourceKind,
  errors: ImportIssue[],
  warnings: ImportIssue[],
): BuiltItem | null {
  const path = `items[${index}]`
  if (!isPlainObject(raw)) {
    issue(errors, path, '必须是对象。')
    return null
  }
  unknownFields(raw, ['stable_id', 'detail_url', 'record'], path, errors)
  if (typeof raw.stable_id !== 'string' || raw.stable_id.trim() === '') {
    issue(errors, `${path}.stable_id`, '必须是非空文本。')
  } else if (byteLength(raw.stable_id) > MAX_STABLE_ID_BYTES) {
    issue(errors, `${path}.stable_id`, `最多 ${MAX_STABLE_ID_BYTES} 字节。`)
  }
  const detailProblem = sourceUrlIssue(raw.detail_url)
  if (detailProblem) issue(errors, `${path}.detail_url`, detailProblem)

  const record = raw.record
  if (!isPlainObject(record)) {
    issue(errors, `${path}.record`, '必须是对象。')
    return null
  }
  const kind = record.kind
  if (
    kind !== 'price_ai' &&
    kind !== 'veridrop' &&
    kind !== 'original_new_api' &&
    kind !== 'administrator'
  ) {
    issue(errors, `${path}.record.kind`, '必须是 price_ai、veridrop、original_new_api 或 administrator。')
    return null
  }
  if (kind !== expectedKind) {
    issue(
      errors,
      `${path}.record.kind`,
      `记录类型 ${kind} 与所选来源类型 ${expectedKind} 不一致；服务端会整批拒绝。`,
    )
  }

  let value: ImportRecord | null = null
  let name = ''
  let website: string | null = null
  let modelCount = 0
  let groupCount = 0
  let ambiguous = false

  if (kind === 'veridrop') {
    unknownFields(record, ['kind', 'label', 'homepage', 'endpoint', 'ambiguous', 'detected_models', 'facts'], `${path}.record`, errors)
    if (!validName(record.label)) {
      issue(errors, `${path}.record.label`, '必须是非空文本，最多 200 字符。')
    } else {
      name = record.label
    }
    website = optionalUrl(record, 'homepage', `${path}.record`, errors) ?? null
    optionalUrl(record, 'endpoint', `${path}.record`, errors)
    if (record.ambiguous !== undefined && typeof record.ambiguous !== 'boolean') {
      issue(errors, `${path}.record.ambiguous`, '必须是布尔值。')
    }
    ambiguous = record.ambiguous === true
    if (record.detected_models !== undefined && record.detected_models !== null) {
      if (!Array.isArray(record.detected_models)) {
        issue(errors, `${path}.record.detected_models`, '必须是模型名称数组。')
      } else {
        if (record.detected_models.length > MAX_DECLARED_MODELS) {
          issue(errors, `${path}.record.detected_models`, `最多 ${MAX_DECLARED_MODELS} 个检测模型。`)
        }
        record.detected_models.slice(0, MAX_DECLARED_MODELS).forEach((model, position) => {
          if (!validName(model)) {
            issue(errors, `${path}.record.detected_models[${position}]`, '必须是非空文本，最多 200 字符。')
          }
        })
      }
    }
    const facts = readFacts(record.facts, `${path}.record.facts`, errors)
    value = {
      kind,
      label: typeof record.label === 'string' ? record.label : '',
      ...(website === null ? {} : { homepage: website }),
      ...(typeof record.endpoint === 'string' ? { endpoint: record.endpoint } : {}),
      ...(record.ambiguous === true ? { ambiguous: true } : {}),
      ...(record.detected_models === undefined || record.detected_models === null
        ? {}
        : { detected_models: record.detected_models as string[] }),
      ...(facts ? { facts } : {}),
    }
  } else if (kind === 'original_new_api') {
    unknownFields(record, ['kind', 'name', 'website_url', 'api_url', 'pricing_url', 'ambiguous', 'pricing'], `${path}.record`, errors)
    if (!validName(record.name)) {
      issue(errors, `${path}.record.name`, '必须是非空文本，最多 200 字符。')
    } else {
      name = record.name
    }
    website = optionalUrl(record, 'website_url', `${path}.record`, errors) ?? null
    optionalUrl(record, 'api_url', `${path}.record`, errors)
    optionalUrl(record, 'pricing_url', `${path}.record`, errors)
    if (record.ambiguous !== undefined && typeof record.ambiguous !== 'boolean') {
      issue(errors, `${path}.record.ambiguous`, '必须是布尔值。')
    }
    ambiguous = record.ambiguous === true
    if (record.pricing === undefined) {
      issue(errors, `${path}.record.pricing`, 'original_new_api 必须提供 pricing。')
      return null
    }
    const pricing = readNewApiPricing(record.pricing, `${path}.record.pricing`, errors, warnings)
    if (!pricing) return null
    modelCount = pricing.data?.length ?? 0
    groupCount = Math.min(
      Math.max(
        pricing.group_ratio ? Object.keys(pricing.group_ratio).length : 0,
        pricing.group_names ? Object.keys(pricing.group_names).length : 0,
      ),
      MAX_GROUPS,
    )
    value = {
      kind,
      name: typeof record.name === 'string' ? record.name : '',
      ...(website === null ? {} : { website_url: website }),
      ...(typeof record.api_url === 'string' ? { api_url: record.api_url } : {}),
      ...(typeof record.pricing_url === 'string' ? { pricing_url: record.pricing_url } : {}),
      ...(record.ambiguous === true ? { ambiguous: true } : {}),
      pricing,
    }
  } else {
    const allowed =
      kind === 'price_ai'
        ? ['kind', 'name', 'website_url', 'api_url', 'pricing_url', 'ambiguous', 'facts']
        : ['kind', 'name', 'website_url', 'api_url', 'pricing_url', 'ambiguous', 'facts']
    unknownFields(record, allowed, `${path}.record`, errors)
    if (!validName(record.name)) {
      issue(errors, `${path}.record.name`, '必须是非空文本，最多 200 字符。')
    } else {
      name = record.name
    }
    website = optionalUrl(record, 'website_url', `${path}.record`, errors) ?? null
    optionalUrl(record, 'api_url', `${path}.record`, errors)
    optionalUrl(record, 'pricing_url', `${path}.record`, errors)
    if (record.ambiguous !== undefined && typeof record.ambiguous !== 'boolean') {
      issue(errors, `${path}.record.ambiguous`, '必须是布尔值。')
    }
    ambiguous = record.ambiguous === true
    const facts = readFacts(record.facts, `${path}.record.facts`, errors)
    modelCount = facts?.declared_models?.length ?? 0
    groupCount = facts?.groups?.length ?? 0
    value = {
      kind,
      name: typeof record.name === 'string' ? record.name : '',
      ...(website === null ? {} : { website_url: website }),
      ...(typeof record.api_url === 'string' ? { api_url: record.api_url } : {}),
      ...(typeof record.pricing_url === 'string' ? { pricing_url: record.pricing_url } : {}),
      ...(record.ambiguous === true ? { ambiguous: true } : {}),
      ...(facts ? { facts } : {}),
    }
  }

  if (website === null && kind !== 'veridrop') {
    warnings.push({
      path: `${path}.record.website_url`,
      message: '缺少官网地址：服务端会用来源隔离的 unconfirmed.invalid 占位身份并标记待核对，不能作为授权依据。',
    })
  }
  if (ambiguous) {
    warnings.push({ path: `${path}.record.ambiguous`, message: '记录被标记为歧义，只作为复核证据。' })
  }

  if (!value) return null
  return {
    value: {
      stable_id: typeof raw.stable_id === 'string' ? raw.stable_id : '',
      detail_url: typeof raw.detail_url === 'string' ? raw.detail_url : '',
      record: value,
    },
    summary: {
      stableId: typeof raw.stable_id === 'string' ? raw.stable_id : '',
      kind,
      name,
      detailUrl: typeof raw.detail_url === 'string' ? raw.detail_url : '',
      websiteUrl: website,
      modelCount,
      groupCount,
      ambiguous,
    },
  }
}

function failed(
  errors: ImportIssue[],
  warnings: ImportIssue[],
  bytes: number,
): ImportValidation {
  return { ok: false, errors, warnings, bytes, request: null, summary: null }
}

export function inspectImportText(text: string, expectedKind: SourceKind): ImportValidation {
  const errors: ImportIssue[] = []
  const warnings: ImportIssue[] = []
  const rawBytes = byteLength(text)
  let cleaned = text
  if (cleaned.charCodeAt(0) === 0xfeff) {
    cleaned = cleaned.slice(1)
    warnings.push({ path: '文件', message: '已忽略开头的 UTF-8 BOM。' })
  }
  if (rawBytes > MAX_IMPORT_BYTES) {
    issue(errors, '文件', `内容为 ${formatImportBytes(rawBytes)}，超过 1 MiB 上限。`)
  }
  if (cleaned.trim() === '') {
    issue(errors, '文件', '请粘贴 JSON 或选择 .json 文件。')
    return failed(errors, warnings, rawBytes)
  }
  if (cleaned.includes('�')) {
    issue(errors, '文件', '包含无法按 UTF-8 解码的字节；请用 UTF-8 重新保存。')
  }
  if (LONE_SURROGATE.test(cleaned)) {
    issue(errors, '文件', '包含不成对的 UTF-16 代理字符，无法作为 UTF-8 发送。')
  }
  if (errors.length) return failed(errors, warnings, rawBytes)

  let parsed: unknown
  try {
    parsed = JSON.parse(cleaned)
  } catch {
    issue(errors, 'JSON', '不是有效的 JSON；未发送任何请求。')
    return failed(errors, warnings, rawBytes)
  }
  if (!isPlainObject(parsed)) {
    issue(errors, 'JSON', '顶层必须是对象。')
    return failed(errors, warnings, rawBytes)
  }
  unknownFields(parsed, ['operation_id', 'captured_at', 'status', 'items'], '', errors)

  const operationId = parsed.operation_id
  if (!isUsableImportOperationId(operationId)) {
    issue(
      errors,
      'operation_id',
      '必须是小写字母开头、仅含小写字母/数字/下划线，最多 64 字符；失败后不能靠换号绕过未决请求。',
    )
  }
  if (!isRfc3339DateTime(parsed.captured_at)) {
    issue(errors, 'captured_at', '必须是带时区的 RFC 3339 日期时间，例如 2026-12-01T00:00:00Z。')
  }
  const status = parsed.status
  if (typeof status !== 'string' || !IMPORT_STATUSES.includes(status as ReceiptStatus)) {
    issue(errors, 'status', `必须是 ${IMPORT_STATUSES.join('、')} 之一。`)
  }

  let itemsRaw: unknown[] = []
  if (parsed.items !== undefined) {
    if (!Array.isArray(parsed.items)) {
      issue(errors, 'items', '必须是数组。')
    } else {
      itemsRaw = parsed.items
    }
  }
  if (itemsRaw.length > MAX_IMPORT_ITEMS) {
    issue(errors, 'items', `最多 ${MAX_IMPORT_ITEMS} 个站点；服务端会以类型错误拒绝。`)
  }
  if (status !== 'success' && itemsRaw.length > 0) {
    issue(errors, 'items', '非 success 状态不得包含 items；服务端会以类型错误拒绝。')
  }
  if (status === 'success' && itemsRaw.length === 0) {
    warnings.push({
      path: 'items',
      message: 'success 状态没有站点：服务端会记录 invalid_data 回执，整批不写目录。',
    })
  }

  const items: ImportItem[] = []
  const summaries: ImportItemSummary[] = []
  const stableIds = new Set<string>()
  itemsRaw.slice(0, MAX_IMPORT_ITEMS).forEach((entry, index) => {
    const built = buildItem(entry, index, expectedKind, errors, warnings)
    if (!built) return
    const stableId = built.value.stable_id
    if (stableId !== '' && stableIds.has(stableId)) {
      issue(errors, `items[${index}].stable_id`, '同批稳定 ID 重复；服务端会整批拒绝。')
    } else if (stableId !== '') {
      stableIds.add(stableId)
    }
    items.push(built.value)
    summaries.push(built.summary)
  })

  if (errors.length || typeof operationId !== 'string' || typeof status !== 'string') {
    return failed(errors, warnings, rawBytes)
  }

  const request: ImportRequest = {
    operation_id: operationId,
    captured_at: parsed.captured_at as string,
    status: status as ReceiptStatus,
    ...(items.length === 0 ? {} : { items }),
  }
  const bytes = byteLength(JSON.stringify(request))
  if (bytes > MAX_IMPORT_BYTES) {
    issue(errors, '文件', `整理后的请求为 ${formatImportBytes(bytes)}，超过 1 MiB 上限。`)
    return failed(errors, warnings, bytes)
  }
  if (errors.length) return failed(errors, warnings, bytes)

  const summary: ImportSummary = {
    operationId,
    capturedAt: request.captured_at,
    status: request.status,
    itemCount: items.length,
    items: summaries,
    modelCount: summaries.reduce((total, item) => total + item.modelCount, 0),
    groupCount: summaries.reduce((total, item) => total + item.groupCount, 0),
    bytes,
  }
  return { ok: true, errors: [], warnings, bytes, request, summary }
}

/**
 * 只用于界面标注“同操作号”。GET 回执没有请求指纹，
 * 即使来源与操作号一致也不能证明当前请求体已写入；结算必须依赖校验过的 POST 回执。
 */
export function receiptMatchesOperation(
  receipt: { source_id?: unknown; operation_id?: unknown } | null | undefined,
  sourceId: string,
  operationId: string,
): boolean {
  return receipt?.source_id === sourceId && receipt.operation_id === operationId
}

const RECEIPT_SOURCE_KINDS: readonly SourceKind[] = [
  'price_ai',
  'veridrop',
  'original_new_api',
  'administrator',
]
const RECEIPT_PERMISSIONS = ['approved_export', 'administrator_owned', 'missing'] as const
const RECEIPT_ACQUISITIONS = ['administrator_import', 'server_fetch'] as const

export interface ReceiptExpectation {
  sourceId: string
  /** POST 回执必须与本次提交的操作号一致；GET 历史回执只校验格式。 */
  operationId?: string
  /** POST 回执必须与所选来源类型一致。 */
  sourceKind?: SourceKind
  /** 默认仍是管理员结构化导入；固定路径刷新显式要求 server_fetch。 */
  acquisition?: 'administrator_import' | 'server_fetch'
}

export type ReceiptValidation =
  | { ok: true; receipt: SourceReceipt }
  | { ok: false; reason: string }

function receiptId(value: unknown): value is string {
  return typeof value === 'string' && value.length > 0 && byteLength(value) <= MAX_RECEIPT_ID_BYTES
}

/**
 * 严格、有限地校验一条回执。来源、操作号、来源类型、状态、时间、许可与快照
 * 任一不符合契约都返回错误；错误响应的成功状态不能被当成导入成功。
 */
export function validateSourceReceipt(
  raw: unknown,
  expected: ReceiptExpectation,
): ReceiptValidation {
  if (!isPlainObject(raw)) return { ok: false, reason: '回执不是对象。' }
  if (raw.source_id !== expected.sourceId) {
    return { ok: false, reason: '回执来源与本次来源不一致。' }
  }
  if (!isUsableImportOperationId(raw.operation_id)) {
    return { ok: false, reason: '回执操作号格式不合法。' }
  }
  if (expected.operationId !== undefined && raw.operation_id !== expected.operationId) {
    return { ok: false, reason: '回执操作号与本次提交不一致。' }
  }
  if (
    typeof raw.source_kind !== 'string' ||
    !RECEIPT_SOURCE_KINDS.includes(raw.source_kind as SourceKind)
  ) {
    return { ok: false, reason: '回执来源类型无法识别。' }
  }
  if (expected.sourceKind !== undefined && raw.source_kind !== expected.sourceKind) {
    return { ok: false, reason: '回执来源类型与所选来源不一致。' }
  }
  if (typeof raw.status !== 'string' || !IMPORT_STATUSES.includes(raw.status as ReceiptStatus)) {
    return { ok: false, reason: '回执状态无法识别。' }
  }
  if (!isRfc3339DateTime(raw.captured_at)) {
    return { ok: false, reason: '回执观察时间不是合法 RFC 3339。' }
  }
  if (
    typeof raw.permission !== 'string' ||
    !RECEIPT_PERMISSIONS.includes(raw.permission as (typeof RECEIPT_PERMISSIONS)[number])
  ) {
    return { ok: false, reason: '回执许可状态无法识别。' }
  }
  if (
    typeof raw.permission_reference !== 'string' ||
    byteLength(raw.permission_reference) > MAX_RECEIPT_TEXT_BYTES
  ) {
    return { ok: false, reason: '回执许可依据格式不合法。' }
  }
  if (
    typeof raw.acquisition !== 'string' ||
    !RECEIPT_ACQUISITIONS.includes(raw.acquisition as (typeof RECEIPT_ACQUISITIONS)[number])
  ) {
    return { ok: false, reason: '回执获取方式无法识别。' }
  }
  const acquisition = expected.acquisition ?? 'administrator_import'
  if (raw.acquisition !== acquisition) {
    return { ok: false, reason: '回执获取方式与预期不一致。' }
  }
  if (!Array.isArray(raw.snapshots)) {
    return { ok: false, reason: '回执快照列表不合法。' }
  }
  if (raw.snapshots.length > MAX_RECEIPT_SNAPSHOTS) {
    return { ok: false, reason: '回执快照数量超出上限。' }
  }
  const snapshots: SnapshotReceipt[] = []
  for (const entry of raw.snapshots) {
    if (!isPlainObject(entry)) return { ok: false, reason: '回执快照不是对象。' }
    if (!receiptId(entry.site_id) || !receiptId(entry.snapshot_id)) {
      return { ok: false, reason: '回执快照标识不合法。' }
    }
    if (typeof entry.review_required !== 'boolean') {
      return { ok: false, reason: '回执快照复核标记不合法。' }
    }
    snapshots.push({
      site_id: entry.site_id,
      snapshot_id: entry.snapshot_id,
      review_required: entry.review_required,
    })
  }
  const status = raw.status as ReceiptStatus
  if (status === 'success') {
    if (snapshots.length === 0) {
      return { ok: false, reason: '成功回执缺少快照。' }
    }
    if (raw.permission === 'missing') {
      return { ok: false, reason: '成功回执不能缺少许可。' }
    }
  } else if (snapshots.length > 0) {
    return { ok: false, reason: '非成功回执不应带快照。' }
  }
  return {
    ok: true,
    receipt: {
      source_id: expected.sourceId,
      operation_id: raw.operation_id,
      status,
      captured_at: raw.captured_at,
      source_kind: raw.source_kind as SourceKind,
      permission: raw.permission,
      permission_reference: raw.permission_reference,
      acquisition,
      snapshots,
    },
  }
}

export type ReceiptsValidation =
  | { ok: true; receipts: SourceReceipts }
  | { ok: false; reason: string }

/** GET 只返回可见的历史回执；结构不合法时整次读取失败，不猜测。 */
export function validateReceiptsEnvelope(raw: unknown, sourceId: string): ReceiptsValidation {
  if (!isPlainObject(raw)) return { ok: false, reason: '回执列表不是对象。' }
  if (!('latest' in raw) || !('last_success' in raw)) {
    return { ok: false, reason: '回执列表缺少 latest 或 last_success。' }
  }
  type ParsedReceipt =
    | { ok: true; receipt: SourceReceipt | null }
    | { ok: false; reason: string }
  const parse = (value: unknown, label: string): ParsedReceipt => {
    if (value === null) return { ok: true, receipt: null }
    const result = validateSourceReceipt(value, { sourceId })
    return result.ok
      ? { ok: true, receipt: result.receipt }
      : { ok: false, reason: `${label}：${result.reason}` }
  }
  const latest = parse(raw.latest, 'latest')
  if (!latest.ok) return { ok: false, reason: latest.reason }
  const lastSuccess = parse(raw.last_success, 'last_success')
  if (!lastSuccess.ok) return { ok: false, reason: lastSuccess.reason }
  if (lastSuccess.receipt && lastSuccess.receipt.status !== 'success') {
    return { ok: false, reason: 'last_success 不是成功回执。' }
  }
  if (latest.receipt === null && lastSuccess.receipt !== null) {
    return { ok: false, reason: 'latest 为空但 last_success 不为空。' }
  }
  return {
    ok: true,
    receipts: { latest: latest.receipt, last_success: lastSuccess.receipt },
  }
}

/** 模板只使用虚构域名；导入不会访问这些地址。 */
export function importTemplate(kind: SourceKind): string {
  const header = {
    operation_id: 'import_one',
    captured_at: '2026-12-01T00:00:00Z',
    status: 'success',
  }
  if (kind === 'veridrop') {
    return JSON.stringify(
      {
        ...header,
        items: [
          {
            stable_id: 'veridrop_one',
            detail_url: 'https://fiction.example.test/relays/one',
            record: {
              kind: 'veridrop',
              label: '虚构检测来源',
              homepage: 'https://fiction.example.test',
              endpoint: 'https://fiction.example.test/relays',
              detected_models: ['fiction-model'],
              facts: { category: '虚构分类' },
            },
          },
        ],
      },
      null,
      2,
    )
  }
  if (kind === 'original_new_api') {
    return JSON.stringify(
      {
        ...header,
        items: [
          {
            stable_id: 'original_one',
            detail_url: 'https://fiction.example.test/api/pricing',
            record: {
              kind: 'original_new_api',
              name: '虚构原站',
              website_url: 'https://fiction.example.test',
              api_url: 'https://fiction.example.test/v1',
              pricing_url: 'https://fiction.example.test/api/pricing',
              pricing: {
                success: true,
                data: [
                  {
                    model_name: 'fiction-model',
                    quota_type: 1,
                    model_price: 0.25,
                    enable_groups: ['default'],
                  },
                ],
                group_ratio: { default: 2 },
                group_names: { default: '标准组原名' },
              },
            },
          },
        ],
      },
      null,
      2,
    )
  }
  return JSON.stringify(
    {
      ...header,
      items: [
        {
          stable_id: `${kind}_one`,
          detail_url: 'https://fiction.example.test/pricing/one',
          record: {
            kind,
            name: '虚构站点',
            website_url: 'https://fiction.example.test',
            pricing_url: 'https://fiction.example.test/pricing',
            facts: {
              category: '虚构分类',
              declared_models: [
                { name: 'fiction-model', price: '0.25', currency: 'CNY', billing_unit: 'request' },
              ],
              groups: [{ key: 'default', name: '默认分组', multiplier: '2' }],
            },
          },
        },
      ],
    },
    null,
    2,
  )
}

/** 只在明确核对后生成新操作号；前缀固定小写，结果符合服务端格式。 */
export function newImportOperationId(prefix = 'import'): string {
  const safe = /^[a-z][a-z0-9_]{0,15}$/.test(prefix) ? prefix : 'import'
  const random = Math.random().toString(36).slice(2, 10)
  return `${safe}_${Date.now().toString(36)}_${random}`.slice(0, 64)
}
