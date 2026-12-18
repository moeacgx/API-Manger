import type {
  AuthorizationState,
  CollectionState,
  GroupInfo,
  GroupRawSource,
  LineItem,
  Quote,
  QuoteState,
  TagSuggestion,
  TagVerdict,
} from '@/api/catalog'
import { compareDecimal, parsePositiveDecimal, type PositiveDecimal } from './decimal-multiplier'

// 目录展示规则：倍率优先，其次单价与口径；缺项显示“待核对”，
// 绝不把未知、过期或不可比的值补成 0，也不让它们参与最低价排序。

export type StatusTone = 'neutral' | 'success' | 'warning' | 'danger'

export interface StatusCopy {
  text: string
  tone: StatusTone
}

export function collectionStatus(state: CollectionState): StatusCopy {
  return state === 'collected'
    ? { text: '已收录', tone: 'success' }
    : { text: '未收录', tone: 'neutral' }
}

export function authorizationStatus(state: AuthorizationState): StatusCopy {
  switch (state) {
    case 'authorized':
      return { text: '已授权', tone: 'success' }
    case 'expired':
      return { text: '授权过期', tone: 'warning' }
    case 'unconfigured':
      return { text: '尚未授权', tone: 'neutral' }
  }
}

export function listingStatus(listed: boolean): StatusCopy {
  return listed ? { text: '已上架', tone: 'success' } : { text: '未上架', tone: 'neutral' }
}

export function quoteStatus(state: QuoteState): StatusCopy {
  switch (state) {
    case 'comparable':
      return { text: '可比报价', tone: 'success' }
    case 'unverified':
      return { text: '待核对', tone: 'warning' }
    case 'stale':
      return { text: '资料过期', tone: 'warning' }
    case 'incomparable':
      return { text: '无可比口径', tone: 'neutral' }
  }
}

const MULTIPLIER_PATTERN = /^-?\d+(?:\.\d+)?$/

/** 只接受服务端给出的十进制字符串；空、非数字一律视为缺项。 */
export function formatMultiplier(value: string | null | undefined): string | null {
  if (typeof value !== 'string') return null
  const text = value.trim()
  if (!text || !MULTIPLIER_PATTERN.test(text)) return null
  return `${text}×`
}

export interface QuotePrimary {
  /** 可比时给出折算倍率文本，否则为 null。 */
  value: string | null
  /** 不可比时给出的原因文本。 */
  gap: string | null
}

/**
 * 折算倍率是主值：仅当 state 为 comparable 且带有效数值时展示。
 * 其他情况给出原因，而不是用 0 或默认充值比例顶替。
 */
export function quotePrimary(quote: Quote): QuotePrimary {
  if (quote.state === 'comparable') {
    const value = formatMultiplier(quote.effective_multiplier)
    if (value) return { value, gap: null }
    return { value: null, gap: '折算倍率待核对' }
  }
  switch (quote.state) {
    case 'unverified':
      return { value: null, gap: '报价待核对' }
    case 'stale':
      return { value: null, gap: '报价已过期' }
    case 'incomparable':
      return { value: null, gap: '无可比计费口径' }
  }
}

/** 标称倍率只作参考，且同样不为缺项补零。 */
export function formatNominal(quote: Quote): string | null {
  const value = formatMultiplier(quote.nominal_multiplier)
  return value ? `标称 ${value}` : null
}

/** 金额展示必须带币种和单位；缺任一项都显示为待核对。 */
export function formatPriceBasis(quote: Quote): string | null {
  const currency = quote.currency?.trim()
  const unit = quote.billing_unit?.trim()
  if (!currency || !unit) return null
  return `${currency} · ${unit}`
}

const dateFormatter = new Intl.DateTimeFormat('zh-CN', {
  dateStyle: 'medium',
  timeStyle: 'short',
})

export function formatTimestamp(value: string | null | undefined): string {
  if (!value) return '未记录'
  const date = new Date(value)
  if (Number.isNaN(date.getTime())) return '未记录'
  return dateFormatter.format(date)
}

/** Original group IDs remain per-row. Shared archive provenance is listed once. */
// 仅移除与归档渠道编号匹配的导入前缀。
export function groupDisplayName(group: GroupInfo): string {
  const channel = group.raw_source?.channel_id
  if (!channel || !group.name.startsWith(`#${channel} `)) return group.name
  const separator = group.name.indexOf(' · ')
  return separator < 0 ? group.name : group.name.slice(separator + 3).trim() || group.name
}

export function groupRawSourceKey(source: GroupRawSource): string {
  return JSON.stringify([source.source, source.channel_id, source.account_id, source.snapshot_id, source.captured_at])
}

export function groupRawSources(groups: readonly GroupInfo[]): GroupRawSource[] {
  const sources = new Map<string, GroupRawSource>()
  for (const group of groups) {
    if (group.raw_source) sources.set(groupRawSourceKey(group.raw_source), group.raw_source)
  }
  return [...sources.values()]
}

/**
 * 展示排序：只有可比且折算倍率是有界正十进制的线路参与比较，按十进制精确升序，不转浮点。
 * 数值相同（如 0.20 与 0.2）是真正的并列，保持原相对顺序，显示值也不改写。
 * 其余（缺项、零、负数、超出后端 Decimal 范围）保持服务端返回的相对顺序排在后面，
 * 任何缺项都不会被当成 0 排到最低。
 */
export function rankLines<T extends { quote: Quote }>(items: readonly T[]): T[] {
  const comparable: { item: T; value: PositiveDecimal }[] = []
  const rest: T[] = []

  for (const item of items) {
    const text = item.quote.state === 'comparable' ? item.quote.effective_multiplier : null
    const value = text ? parsePositiveDecimal(text) : null
    if (value) comparable.push({ item, value })
    else rest.push(item)
  }

  comparable.sort((a, b) => compareDecimal(a.value, b.value))
  return [...comparable.map((entry) => entry.item), ...rest]
}

export interface ClassificationDiff {
  /** 建议匹配、但尚未确认的标签。 */
  suggestedOnly: string[]
  /** 已确认、但没有出现在最新建议匹配里的标签。 */
  confirmedOnly: string[]
  differs: boolean
}

/**
 * 建议是对象数组，只有 verdict=match 才算正向候选。
 * 同一标签可能有多条历史建议：后端按 created_at 倒序返回，这里以最新一条为准，
 * 旧记录不会覆盖新结论。确认值原样保留，不由建议改写。
 */
export function positiveSuggestionKeys(suggestions: readonly TagSuggestion[]): string[] {
  const seen = new Set<string>()
  const result: string[] = []
  for (const suggestion of suggestions) {
    if (seen.has(suggestion.key)) continue
    seen.add(suggestion.key)
    if (suggestion.verdict === 'match') result.push(suggestion.key)
  }
  return result
}

/** 每个标签的最新建议（后端按 created_at 倒序，先出现的为准）。 */
export function latestSuggestions(
  suggestions: readonly TagSuggestion[],
): Map<string, TagSuggestion> {
  const result = new Map<string, TagSuggestion>()
  for (const suggestion of suggestions) {
    if (!result.has(suggestion.key)) result.set(suggestion.key, suggestion)
  }
  return result
}

export function groupSuggestionsByVerdict(
  suggestions: readonly TagSuggestion[],
): Record<TagVerdict, TagSuggestion[]> {
  return {
    match: suggestions.filter((suggestion) => suggestion.verdict === 'match'),
    no_match: suggestions.filter((suggestion) => suggestion.verdict === 'no_match'),
    insufficient: suggestions.filter((suggestion) => suggestion.verdict === 'insufficient'),
  }
}

export function verdictStatus(verdict: TagVerdict): StatusCopy {
  switch (verdict) {
    case 'match':
      return { text: '建议匹配', tone: 'success' }
    case 'no_match':
      return { text: '建议不匹配', tone: 'neutral' }
    case 'insufficient':
      return { text: '证据不足', tone: 'warning' }
  }
}

/** 后端 confidence 是 0–100 的整数（Rust u8）；缺值不猜成 0。 */
export function formatConfidence(confidence: number): string {
  if (!Number.isFinite(confidence)) return '未提供'
  const clamped = Math.min(100, Math.max(0, Math.round(confidence)))
  return `${clamped}%`
}

/** 建议与确认分开保存：这里只做可读的差异，不合并、不改写确认值。 */
export function classificationDiff(
  confirmed: readonly string[],
  suggestions: readonly TagSuggestion[],
): ClassificationDiff {
  const positive = positiveSuggestionKeys(suggestions)
  const confirmedSet = new Set(confirmed)
  const suggestedSet = new Set(positive)
  const suggestedOnly = positive.filter((key) => !confirmedSet.has(key))
  const confirmedOnly = confirmed.filter((key) => !suggestedSet.has(key))
  return {
    suggestedOnly,
    confirmedOnly,
    differs: suggestedOnly.length > 0 || confirmedOnly.length > 0,
  }
}

/** 站点原始字段：把任意值转成可读文本，空值说明为“未提供”，不当作 0。 */
export function formatRawValue(value: unknown): string {
  if (value === null || value === undefined) return '未提供'
  if (typeof value === 'string') return value.trim() ? value : '未提供'
  if (typeof value === 'number' || typeof value === 'boolean') return String(value)
  if (Array.isArray(value)) {
    if (value.length === 0) return '未提供'
    return value.map((entry) => formatRawValue(entry)).join('、')
  }
  if (typeof value === 'object') {
    try {
      return JSON.stringify(value)
    } catch {
      return '未提供'
    }
  }
  return String(value)
}

/** 已上架线路数量 / 总线路数量，用于把“已上架”和收录、授权分开呈现。 */
export function listingCounts(lines: readonly { listed: boolean }[]): {
  listed: number
  total: number
} {
  return { listed: lines.filter((line) => line.listed).length, total: lines.length }
}

/**
 * 来源地址防御：只有绝对 http/https 且不含账号密码时才允许作为外链。
 * javascript:、data:、相对路径和带 userinfo 的地址都只按文本显示，不生成 href。
 */
export function safeExternalUrl(value: string): string | null {
  const text = value.trim()
  if (!text) return null
  let url: URL
  try {
    url = new URL(text)
  } catch {
    return null
  }
  if (url.protocol !== 'http:' && url.protocol !== 'https:') return null
  if (url.hostname.replace(/\.$/, '') === 'unconfirmed.invalid') return null
  if (url.username || url.password) return null
  return url.href
}

export function siteEntryText(value: string, hostOnly = false): string {
  const href = safeExternalUrl(value)
  if (!href) return '官网待核对'
  return hostOnly ? new URL(href).hostname : value
}

/** 模型线路表中的主行标识：同名模型来自不同站点或分组时保持独立。 */
export function lineRowKey(line: LineItem): string {
  return `${line.site_id}:${line.group_id}:${line.id}`
}
