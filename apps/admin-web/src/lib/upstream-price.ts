// 上游参考价：只读取来源快照里已经明确记录的站点级单价。
//
// 数据来自抽屉已经在用的 /discovery/sites/:id/sources 快照（catalog.source.v1 的
// fields.declared_models），这里不发起任何请求，也不改变原来的读取时机。
//
// 只接受同时满足以下条件的条目：
// - 来源在当前站点的能力清单里，且已启用、许可已登记（界面可依据的唯一授权信号）；
// - 快照状态为 reported，且来源记录没有标记 review_required；
// - model / price / currency / billing_unit 都是已存的非空字符串，价格是明确的正十进制数。
// 任一项不明确就整条跳过：不补 0、不猜币种或计费口径、不用别的快照顶替。
//
// 安全投影本身不含分组归属，所以结果只能当站点公开参考：
// 不归到任何分组，不跨比例或时点合并，也不取最低值。

import type { DiscoverySource, SourceField, SourceHistoryItem } from '@/api/sources'
import { parsePositiveDecimal } from './decimal-multiplier'

export interface UpstreamReferencePrice {
  /** 快照与条目序号，用于稳定列表 key。 */
  key: string
  /** 能力清单里的来源标识（已去掉 discovery: 前缀）。 */
  sourceId: string
  modelName: string
  price: string
  currency: string
  billingUnit: string
  capturedAt: string
  url: string
}

const SOURCE_PREFIX = 'discovery:'

/** 来源历史用 discovery:<id>，能力清单用 <id>；只做前缀归一，不改其它字符。 */
export function capabilitySourceId(sourceId: string): string {
  return sourceId.startsWith(SOURCE_PREFIX) ? sourceId.slice(SOURCE_PREFIX.length) : sourceId
}

function text(value: unknown): string | null {
  if (typeof value !== 'string') return null
  const trimmed = value.trim()
  return trimmed ? trimmed : null
}

function declaredModels(field: SourceField | undefined): readonly unknown[] {
  if (!field || field.state !== 'reported') return []
  return Array.isArray(field.value) ? field.value : []
}

/**
 * 从来源快照里取出可以展示的上游参考价。
 * 相同来源、相同模型与相同数值的重复快照只保留最新一条（历史按采集时间从新到旧）；
 * 数值不同的记录各自保留，不比较、不合并。
 */
export function upstreamReferencePrices(
  items: readonly SourceHistoryItem[],
  sources: readonly DiscoverySource[],
): UpstreamReferencePrice[] {
  const authorized = new Set(
    sources.filter((entry) => entry.enabled && entry.permission_configured).map((entry) => entry.id),
  )
  if (authorized.size === 0) return []

  const result: UpstreamReferencePrice[] = []
  const seen = new Set<string>()

  for (const item of items) {
    if (item.review_required || item.raw_snapshot?.projection !== 'catalog.source.v1') continue
    const sourceId = capabilitySourceId(item.source_id)
    if (!authorized.has(sourceId)) continue

    const field = item.raw_snapshot.fields?.declared_models
    declaredModels(field).forEach((raw, index) => {
      if (!raw || typeof raw !== 'object') return
      const record = raw as Record<string, unknown>
      const modelName = text(record.name)
      const price = text(record.price)
      const currency = text(record.currency)
      const billingUnit = text(record.billing_unit)
      if (!modelName || !price || !currency || !billingUnit) return
      if (!parsePositiveDecimal(price)) return

      const identity = `${sourceId}\u0000${modelName}\u0000${price}\u0000${currency}\u0000${billingUnit}`
      if (seen.has(identity)) return
      seen.add(identity)

      result.push({
        key: `${item.snapshot_id}:${index}`,
        sourceId,
        modelName,
        price,
        currency,
        billingUnit,
        capturedAt: item.captured_at,
        url: field?.source_url ?? item.url,
      })
    })
  }

  result.sort(
    (a, b) => a.modelName.localeCompare(b.modelName, 'zh-CN') || a.sourceId.localeCompare(b.sourceId),
  )
  return result
}
